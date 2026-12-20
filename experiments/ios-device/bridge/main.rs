// Development only. A single loopback session owns one simulator contact.
use bytes::Bytes;
use http_body_util::Full;
use hyper::{Method, Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    env,
    fs::File,
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::timeout,
};

type Reply = Response<Full<Bytes>>;
type Frame = (u64, Bytes);

fn reply(code: u16, kind: &str, data: impl Into<Bytes>) -> Reply {
    Response::builder().status(code)
        .header("Content-Type", kind)
        .header("Cache-Control", "no-store")
        .header("Content-Security-Policy", "default-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'")
        .header("Referrer-Policy", "same-origin")
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(data.into())).unwrap()
}

fn empty(code: u16) -> Reply {
    reply(code, "text/plain", "")
}

fn read_frame(src: &mut impl Read) -> io::Result<Bytes> {
    let mut header = [0; 12];
    src.read_exact(&mut header)?;
    let width = u32::from_le_bytes(header[..4].try_into().unwrap());
    let height = u32::from_le_bytes(header[4..8].try_into().unwrap());
    // A full display frame must never reach the page.
    if (width, height) != (960, 576) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected crop {width} x {height}"),
        ));
    }
    let size = u32::from_le_bytes(header[8..].try_into().unwrap());
    if size == 0 || size > 3 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid deflate size",
        ));
    }
    let mut pixels = vec![0; size as usize];
    src.read_exact(&mut pixels)?;
    Ok(pixels.into())
}

fn touch(value: &str) -> Option<(u8, f64, f64)> {
    let mut tokens = value.split_ascii_whitespace();
    let phase = tokens.next()?.parse::<u8>().ok()?;
    let x = tokens.next()?.parse::<f64>().ok()?;
    let y = tokens.next()?.parse::<f64>().ok()?;
    (tokens.next().is_none() && phase <= 2 && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
        .then_some((phase, x, y))
}

struct Session {
    prefix: String,
    host: String,
    frames: watch::Receiver<Frame>,
    input: mpsc::Sender<(u8, f64, f64)>,
}

impl Session {
    async fn handle(&self, req: Request<Incoming>) -> Reply {
        if req.headers().get("host").and_then(|v| v.to_str().ok()) != Some(&self.host) {
            return empty(403);
        }
        if req.method() == Method::GET && req.uri().path() == "/favicon.ico" {
            return empty(204);
        }
        let Some(path) = req.uri().path().strip_prefix(&self.prefix) else {
            return empty(404);
        };
        match (req.method(), path) {
            (&Method::GET, "") => reply(
                200,
                "text/html; charset=utf-8",
                include_bytes!("../index.html").as_slice(),
            ),
            (&Method::GET, "app.js") => reply(
                200,
                "text/javascript; charset=utf-8",
                include_bytes!("../app.js").as_slice(),
            ),
            (&Method::GET, "frame") => {
                let Some(after) = req.uri().query().and_then(|q| q.parse::<u64>().ok()) else {
                    return empty(400);
                };
                // Long polling keeps at most one latest frame even on a slow tab.
                let mut frames = self.frames.clone();
                let result = timeout(
                    Duration::from_secs(8),
                    frames.wait_for(|(seq, _)| *seq > after),
                )
                .await;
                match result {
                    Err(_) => empty(204),
                    Ok(Err(_)) => empty(503),
                    Ok(Ok(frame)) => {
                        let mut res = reply(200, "application/octet-stream", frame.1.clone());
                        res.headers_mut().insert("X-Frame", frame.0.into());
                        res.headers_mut().insert(
                            "Content-Encoding",
                            hyper::header::HeaderValue::from_static("deflate"),
                        );
                        res
                    }
                }
            }
            (&Method::POST, "input") => {
                if req.headers().get("origin").and_then(|h| h.to_str().ok())
                    != Some(&format!("http://{}", self.host))
                {
                    return empty(403);
                }
                let Some(event) = req
                    .headers()
                    .get("x-touch")
                    .and_then(|h| h.to_str().ok())
                    .and_then(touch)
                else {
                    return empty(400);
                };
                if self.input.try_send(event).is_err() {
                    return empty(503);
                }
                empty(204)
            }
            _ => empty(404),
        }
    }
}

async fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let mut key = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut key)?;
    let server = TcpListener::bind("127.0.0.1:0").await?;
    let host = server.local_addr()?.to_string();
    let prefix = format!("/{:032x}/", u128::from_ne_bytes(key));
    let mut helper = Command::new(args.next().expect("macOS host executable"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pixels = helper.stdout.take().unwrap();
    let mut controls = helper.stdin.take().unwrap();
    let (publish, frames) = watch::channel((0, Bytes::new()));
    let (input, mut events) = mpsc::channel(16);
    std::thread::spawn(move || {
        for seq in 1.. {
            match read_frame(&mut pixels) {
                Ok(data) => {
                    if publish.send((seq, data)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    eprintln!("Frame source stopped: {e}");
                    break;
                }
            }
        }
        let _ = helper.kill();
        let _ = helper.wait();
        std::process::exit(1);
    });
    std::thread::spawn(move || {
        while let Some((phase, x, y)) = events.blocking_recv() {
            if writeln!(controls, "{phase} {x} {y}").is_err() {
                break;
            }
        }
    });
    println!("http://{host}{prefix}");
    io::stdout().flush()?;
    let session = Arc::new(Session {
        host,
        prefix,
        frames,
        input,
    });
    loop {
        let (socket, _) = server.accept().await?;
        socket.set_nodelay(true)?;
        let shared = session.clone();
        tokio::spawn(async move {
            let serve = service_fn(move |req| {
                let state = shared.clone();
                async move { Ok::<_, Infallible>(state.handle(req).await) }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(socket), serve)
                .await;
        });
    }
}
fn main() -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_input() {
        assert_eq!(touch("1 0.3 1"), Some((1, 0.3, 1.0)));
        for s in ["1 NaN 0", "2 1 -1", "3 1 0", "0 0 2", "1 1 1 1", "1 0"] {
            assert!(touch(s).is_none());
        }
    }
    #[test]
    fn packet_boundaries() {
        let mut data = [960_u32, 576, 3].map(u32::to_le_bytes).concat();
        data.extend([1, 2, 3, 4]);
        let mut src = data.as_slice();
        assert_eq!(read_frame(&mut src).unwrap().as_ref(), &[1, 2, 3]);
        assert_eq!(src, &[4]);
    }

    #[test]
    fn reject_uncropped_or_incomplete_images() {
        for (w, h, size) in [
            (1206u32, 2622u32, 3u32),
            (960, 576, 4),
            (960, 576, u32::MAX),
            (960, 576, 0),
        ] {
            let mut data = [w.to_le_bytes(), h.to_le_bytes(), size.to_le_bytes()].concat();
            data.extend([1, 2, 3]);
            assert!(read_frame(&mut data.as_slice()).is_err());
        }
    }
}
