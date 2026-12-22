// Development only. A single loopback session owns one simulator contact.
use bytes::{Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Method, Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible,
    env,
    fs::File,
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::derive_accept_key,
        protocol::{Role, WebSocketConfig},
    },
};

type Reply = Response<Full<Bytes>>;
type Input = (u8, f64, f64, u32);
// Everything a page can ask of the native side, in the order it asked.
enum Action {
    Touch(Input),
    Reset,
    Story(String),
}
type History = Arc<Mutex<[(u32, f64); 256]>>;

#[derive(Default)]
struct Frame {
    seq: u64,
    id: u32,
    ingress: f64,
    hid: f64,
    sampled: f64,
    encoded: f64,
    data: Bytes,
}

impl Frame {
    fn timing(&self) -> [f64; 7] {
        [
            self.seq as f64,
            self.id as f64,
            self.ingress,
            self.hid,
            self.sampled,
            self.encoded,
            now(),
        ]
    }

    fn packet(&self) -> Bytes {
        let mut packet = BytesMut::with_capacity(56 + self.data.len());
        for value in self.timing() {
            packet.extend_from_slice(&value.to_le_bytes());
        }
        packet.extend_from_slice(&self.data);
        packet.freeze()
    }
}

// Use the same time base as the helper and the Simulator guest.
#[cfg(target_os = "macos")]
fn now() -> f64 {
    #[repr(C)]
    struct Scale {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(scale: *mut Scale) -> i32;
    }
    static SCALE: OnceLock<f64> = OnceLock::new();
    let ms = SCALE.get_or_init(|| {
        let mut scale = Scale { numer: 0, denom: 0 };
        // SAFETY: the pointer is writable and matches mach_timebase_info_data_t.
        assert_eq!(unsafe { mach_timebase_info(&mut scale) }, 0);
        f64::from(scale.numer) / f64::from(scale.denom) / 1e6
    });
    // SAFETY: mach_absolute_time takes no arguments and has no preconditions.
    (unsafe { mach_absolute_time() }) as f64 * ms
}

#[cfg(not(target_os = "macos"))]
fn now() -> f64 {
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1e3
}

fn reply(code: u16, kind: &str, data: impl Into<Bytes>) -> Reply {
    Response::builder().status(code)
        .header("Content-Type", kind)
        .header("Cache-Control", "no-store")
        .header("Content-Security-Policy", "default-src 'self'; connect-src 'self' ws://127.0.0.1:*; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'")
        .header("Referrer-Policy", "same-origin")
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(data.into())).unwrap()
}

fn empty(code: u16) -> Reply {
    reply(code, "text/plain", "")
}

fn read_frame(src: &mut impl Read) -> io::Result<Frame> {
    let mut header = [0; 40];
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
    let size = u32::from_le_bytes(header[8..12].try_into().unwrap());
    if size == 0 || size > 3 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid deflate size",
        ));
    }
    let mut pixels = vec![0; size as usize];
    src.read_exact(&mut pixels)?;
    Ok(Frame {
        id: u32::from_le_bytes(header[12..16].try_into().unwrap()),
        hid: f64::from_le_bytes(header[16..24].try_into().unwrap()),
        sampled: f64::from_le_bytes(header[24..32].try_into().unwrap()),
        encoded: f64::from_le_bytes(header[32..40].try_into().unwrap()),
        data: pixels.into(),
        ..Frame::default()
    })
}

fn touch(value: &str) -> Option<Input> {
    let mut tokens = value.split_ascii_whitespace();
    let phase = tokens.next()?.parse::<u8>().ok()?;
    let x = tokens.next()?.parse::<f64>().ok()?;
    let y = tokens.next()?.parse::<f64>().ok()?;
    let id = tokens.next()?.parse::<u32>().ok()?;
    (id != 0
        && tokens.next().is_none()
        && phase <= 2
        && (0.0..=1.0).contains(&x)
        && (0.0..=1.0).contains(&y))
    .then_some((phase, x, y, id))
}

// An ID crosses a FIFO and a line protocol, so allow only words and hyphens.
fn story(value: &str) -> Option<&str> {
    let id = value.strip_prefix("story ")?;
    (id.len() <= 48
        && id.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }))
    .then_some(id)
}

struct Session {
    prefix: String,
    host: String,
    origin: String,
    frames: watch::Receiver<Frame>,
    input: mpsc::Sender<Action>,
    history: History,
    baseline: bool,
    platform: &'static str,
    can_reset: bool,
}

impl Session {
    fn submit(&self, event: Input) -> bool {
        let id = event.3;
        self.history.lock().unwrap()[id as usize % 256] = (id, now());
        self.input.try_send(Action::Touch(event)).is_ok()
    }

    async fn stream(&self, upgraded: hyper::upgrade::Upgraded) {
        let config = WebSocketConfig::default()
            .max_message_size(Some(128))
            .max_frame_size(Some(128));
        let mut socket =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(config))
                .await;
        let mut frames = self.frames.clone();
        if frames.borrow().seq > 0 {
            frames.mark_changed();
        }
        // One frame in flight. Never build up a backlog of stale pixels, and
        // keep reading touch even while the page is busy decoding a frame.
        let mut pending = false;
        let mut down = None;
        loop {
            tokio::select! {
                changed = frames.changed(), if !pending => {
                    if changed.is_err() { break; }
                    let packet = frames.borrow_and_update().packet();
                    if socket.send(Message::Binary(packet)).await.is_err() { break; }
                    pending = true;
                }
                received = socket.next() => match received {
                    Some(Ok(Message::Text(line))) if line.as_str() == "ack" && pending => pending = false,
                    Some(Ok(Message::Text(line))) if self.can_reset && line.as_str() == "reset" => {
                        if down.is_none() && self.input.try_send(Action::Reset).is_err() { break; }
                    }
                    Some(Ok(Message::Text(line))) if self.can_reset && line.as_str().starts_with("story ") => {
                        let Some(id) = story(line.as_str()) else { break; };
                        if down.is_none() && self.input.try_send(Action::Story(id.to_owned())).is_err() { break; }
                    }
                    Some(Ok(Message::Text(line))) => {
                        let Some(event) = touch(line.as_str()) else { break; };
                        if !self.submit(event) { break; }
                        down = (event.0 != 2).then_some(event);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                }
            }
        }
        if let Some((_, x, y, id)) = down {
            let _ = self.input.send(Action::Touch((2, x, y, id))).await;
        }
    }

    async fn handle(self: Arc<Self>, mut req: Request<Incoming>) -> Reply {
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
                include_str!("../index.html").replace(
                    "<body>",
                    &format!(r#"<body data-standalone="{}">"#, self.platform),
                ),
            ),
            (&Method::GET, "app.js") => reply(
                200,
                "text/javascript; charset=utf-8",
                format!(
                    "const baseline = {};\n{}",
                    self.baseline,
                    include_str!("../app.js")
                ),
            ),
            (&Method::GET, "live") if !self.baseline => {
                let headers = req.headers();
                if headers.get("origin").and_then(|h| h.to_str().ok())
                    != Some(self.origin.as_str())
                {
                    return empty(403);
                }
                let Some(key) = headers.get("sec-websocket-key") else {
                    return empty(400);
                };
                if !headers
                    .get("upgrade")
                    .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
                    || !headers
                        .get("sec-websocket-version")
                        .is_some_and(|v| v == "13")
                    || !headers
                        .get("connection")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|s| {
                            s.split(',')
                                .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
                        })
                {
                    return empty(400);
                }
                let accept = derive_accept_key(key.as_bytes());
                let upgrade = hyper::upgrade::on(&mut req);
                tokio::spawn(async move {
                    if let Ok(io) = upgrade.await {
                        self.stream(io).await;
                    }
                });
                Response::builder()
                    .status(101)
                    .header("Connection", "Upgrade")
                    .header("Upgrade", "websocket")
                    .header("Sec-WebSocket-Accept", accept)
                    .body(Full::new(Bytes::new()))
                    .unwrap()
            }
            (&Method::GET, "frame") if self.baseline => {
                let Some(after) = req.uri().query().and_then(|q| q.parse::<u64>().ok()) else {
                    return empty(400);
                };
                // Long polling keeps at most one latest frame even on a slow tab.
                let mut frames = self.frames.clone();
                let result =
                    timeout(Duration::from_secs(8), frames.wait_for(|f| f.seq > after)).await;
                match result {
                    Err(_) => empty(204),
                    Ok(Err(_)) => empty(503),
                    Ok(Ok(frame)) => {
                        let mut res = reply(200, "application/octet-stream", frame.data.clone());
                        let timing = frame.timing().map(|v| v.to_string()).join(",");
                        res.headers_mut()
                            .insert("X-Timing", timing.parse().unwrap());
                        res.headers_mut().insert(
                            "Content-Encoding",
                            hyper::header::HeaderValue::from_static("deflate"),
                        );
                        res
                    }
                }
            }
            (&Method::POST, "input") if self.baseline => {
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
                if !self.submit(event) {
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
    let endpoint = args.next().expect("host executable or --android");
    let android = endpoint == "--android";
    let mut helper = None;
    let (mut pixels, mut controls): (Box<dyn Read + Send>, Box<dyn Write + Send>);
    if android {
        let path = args.next().expect("ADB socket");
        let token = env::var("WHIT_SOCKET_TOKEN").expect("ADB session");
        use std::os::unix::net::UnixStream;
        #[cfg(target_os = "linux")]
        let mut stream = if let Some(name) = path.to_str().and_then(|s| s.strip_prefix('@')) {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
            UnixStream::connect_addr(&addr)?
        } else {
            UnixStream::connect(path)?
        };
        #[cfg(not(target_os = "linux"))]
        let mut stream = UnixStream::connect(path)?;
        writeln!(stream, "{token}")?;
        pixels = Box::new(stream.try_clone()?);
        controls = Box::new(stream);
    } else {
        let mut child = Command::new(endpoint)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        pixels = Box::new(child.stdout.take().unwrap());
        controls = Box::new(child.stdin.take().unwrap());
        helper = Some(child);
    }
    // A paired viewer has one dedicated loopback origin for both streams.
    // Only the supervisor can configure it, never a browser request.
    let origin = env::var("WHIT_VIEWER_ORIGIN").unwrap_or_else(|_| format!("http://{host}"));
    if !origin
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| port != 0)
    {
        return Err(io::Error::other("expected a loopback viewer origin"));
    }
    let mut reset = if android {
        None
    } else {
        env::var_os("WHIT_RESET_FIFO")
            .map(|path| File::options().write(true).open(path))
            .transpose()?
    };
    let can_reset = android || reset.is_some();
    let (publish, frames) = watch::channel(Frame::default());
    let history: History = Arc::new(Mutex::new([(0, 0.); 256]));
    let timestamps = Arc::clone(&history);
    let (input, mut events) = mpsc::channel(16);
    std::thread::spawn(move || {
        for seq in 1.. {
            match read_frame(&mut pixels) {
                Ok(mut frame) => {
                    frame.seq = seq;
                    let (id, ingress) = timestamps.lock().unwrap()[frame.id as usize % 256];
                    if id == frame.id {
                        frame.ingress = ingress;
                    }
                    if publish.send(frame).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    eprintln!("Frame source stopped: {e}");
                    break;
                }
            }
        }
        if let Some(mut child) = helper {
            let _ = child.kill();
            let _ = child.wait();
        }
        std::process::exit(1);
    });
    std::thread::spawn(move || {
        while let Some(action) = events.blocking_recv() {
            // UIKit takes view commands on its own FIFO, in one short write.
            let sent = match (action, reset.as_mut()) {
                (Action::Touch((phase, x, y, id)), _) => {
                    controls.write_all(format!("{phase} {x} {y} {id}\n").as_bytes())
                }
                (Action::Reset, Some(fifo)) => fifo.write_all(b"+"),
                (Action::Reset, None) => controls.write_all(b"reset\n"),
                (Action::Story(id), Some(fifo)) => fifo.write_all(format!("@{id}\n").as_bytes()),
                (Action::Story(id), None) => {
                    controls.write_all(format!("story {id}\n").as_bytes())
                }
            };
            if sent.is_err() {
                break;
            }
        }
    });
    if android {
        // A bound ADB socket does not imply a visible app. Advertise the
        // catalog only after its first complete frame has arrived.
        let mut ready = frames.clone();
        timeout(Duration::from_secs(20), ready.wait_for(|f| f.seq != 0))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no Android frame"))?
            .map_err(|_| io::Error::other("Android frame source closed"))?;
    }
    println!("http://{host}{prefix}");
    io::stdout().flush()?;
    let session = Arc::new(Session {
        host,
        origin,
        prefix,
        frames,
        input,
        history,
        platform: if android { "android" } else { "ios" },
        can_reset,
        baseline: !android && env::var("WHIT_BASELINE").as_deref() == Ok("1"),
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
                .with_upgrades()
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
        assert_eq!(touch("1 0.3 1 13"), Some((1, 0.3, 1.0, 13)));
        for s in [
            "1 NaN 0 1",
            "2 1 -1 1",
            "3 1 0 1",
            "0 0 2 1",
            "1 1 1 1 1",
            "1 0",
            "1 0 0 0",
            "1 1 1",
            "1 1 1 -1",
        ] {
            assert!(touch(s).is_none());
        }
    }
    #[test]
    fn story_ids_stay_on_one_line() {
        assert_eq!(story("story position-pad"), Some("position-pad"));
        assert_eq!(story("story h1"), Some("h1"));
        for s in [
            "story ",
            "story",
            "story -a",
            "story a-",
            "story a--b",
            "story A",
            "story a b",
            "story a\n+",
            "story ../a",
        ] {
            assert!(story(s).is_none(), "{s:?}");
        }
        assert!(story(&format!("story {}", "a".repeat(49))).is_none());
    }
    #[test]
    fn packet_boundaries() {
        let mut data = [960_u32, 576, 3, 42].map(u32::to_le_bytes).concat();
        data.extend([1.5, 2.0, 2.5].map(f64::to_le_bytes).concat());
        data.extend([1, 2, 3, 4]);
        let mut src = data.as_slice();
        let frame = read_frame(&mut src).unwrap();
        assert_eq!(frame.id, 42);
        assert_eq!((frame.hid, frame.sampled, frame.encoded), (1.5, 2., 2.5));
        let packet = frame.packet();
        assert_eq!(&packet[8..16], &42.0_f64.to_le_bytes());
        assert_eq!(&packet[56..], &[1, 2, 3]);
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
            data.resize(40, 0);
            data.extend([1, 2, 3]);
            assert!(read_frame(&mut data.as_slice()).is_err());
        }
    }
}
