//! Relay one native component to one page. The page gets the newest complete
//! frame and the component gets its touches.
use crate::stage::Stage;
use bytes::{Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::derive_accept_key,
        protocol::{Role, WebSocketConfig},
    },
};

pub type Reply = Response<Full<Bytes>>;
type Input = (u8, f64, f64, u32);
// Everything a page can ask of the native side, in the order it asked.
enum Action {
    Touch(Input),
    Reset,
    Story(String),
    Close,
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

pub fn empty(code: u16) -> Reply {
    Response::builder()
        .status(code)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Full::new(Bytes::new()))
        .unwrap()
}

/// Read a frame of exactly `crop` pixels.
fn read_frame(src: &mut impl Read, crop: (u32, u32)) -> io::Result<Frame> {
    let mut header = [0; 40];
    src.read_exact(&mut header)?;
    let width = u32::from_le_bytes(header[..4].try_into().unwrap());
    let height = u32::from_le_bytes(header[4..8].try_into().unwrap());
    // A full display frame must never reach the page.
    if (width, height) != crop {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected crop {width} x {height}"),
        ));
    }
    let size = u32::from_le_bytes(header[8..12].try_into().unwrap());
    // The apps never send more than the pixels and a little more.
    let limit = (3 << 20).max(width * height * 4 + 4096);
    if size == 0 || size > limit {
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

/// An ID crosses a pipe and a line protocol, so allow only words and hyphens.
pub fn is_id(id: &str) -> bool {
    id.len() <= 48
        && id.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn story(value: &str) -> Option<&str> {
    value.strip_prefix("story ").filter(|id| is_id(id))
}

/// One running component. Dropping every handle ends its connections.
pub struct Source {
    frames: watch::Receiver<Frame>,
    input: mpsc::Sender<Action>,
    history: History,
    selected: Mutex<Option<Selected>>,
}

/// The story that a page asked for last.
struct Selected {
    id: String,
    /// The newest frame when a page first asked for any story. Up to here the
    /// app may only have shown what it starts with.
    before: u64,
}

/// Resolves once the component can no longer send or receive.
pub struct Ended(mpsc::UnboundedReceiver<String>);

impl Ended {
    pub async fn wait(&mut self) -> String {
        self.0.recv().await.unwrap_or_default()
    }
}

/// Connect to a component. UIKit takes view commands on a separate pipe.
/// Every frame must have the pixels of the stage.
pub fn connect(
    mut pixels: impl Read + Send + 'static,
    controls: impl Write + Send + 'static,
    mut view: Option<Box<dyn Write + Send>>,
    stage: Stage,
) -> (Arc<Source>, Ended) {
    let (publish, frames) = watch::channel(Frame::default());
    let history: History = Arc::new(Mutex::new([(0, 0.); 256]));
    let timestamps = Arc::clone(&history);
    let (input, mut events) = mpsc::channel(16);
    let (ended, end) = mpsc::unbounded_channel();
    let failed = ended.clone();
    std::thread::spawn(move || {
        for seq in 1.. {
            match read_frame(&mut pixels, stage.pixels()) {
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
                Err(error) => {
                    let _ = ended.send(format!("frames stopped: {error}"));
                    break;
                }
            }
        }
    });
    std::thread::spawn(move || {
        // Closing the controls releases a contact that is still down.
        let mut controls = controls;
        while let Some(action) = events.blocking_recv() {
            let sent = match (action, view.as_mut()) {
                (Action::Close, _) => return,
                (Action::Touch((phase, x, y, id)), _) => {
                    controls.write_all(format!("{phase} {x} {y} {id}\n").as_bytes())
                }
                (Action::Reset, Some(view)) => view.write_all(b"+"),
                (Action::Reset, None) => controls.write_all(b"reset\n"),
                // One short write, so that no other command lands inside it.
                (Action::Story(id), Some(view)) => view.write_all(format!("@{id}\n").as_bytes()),
                (Action::Story(id), None) => controls.write_all(format!("story {id}\n").as_bytes()),
            };
            if let Err(error) = sent {
                let _ = failed.send(format!("input stopped: {error}"));
                return;
            }
        }
    });
    (
        Arc::new(Source {
            frames,
            input,
            history,
            selected: Mutex::new(None),
        }),
        Ended(end),
    )
}

impl Source {
    pub async fn first_frame(&self) -> bool {
        self.frames
            .clone()
            .wait_for(|frame| frame.seq != 0)
            .await
            .is_ok()
    }

    /// Release any contact and close the component's input. Do not wait for a
    /// component that has stopped reading. Its process is stopped next.
    pub async fn close(&self) {
        let close = self.input.send(Action::Close);
        let _ = tokio::time::timeout(Duration::from_secs(1), close).await;
    }

    fn submit(&self, event: Input) -> bool {
        let id = event.3;
        self.history.lock().unwrap()[id as usize % 256] = (id, now());
        self.input.try_send(Action::Touch(event)).is_ok()
    }

    /// Ask for a story. The app ignores the one it already shows, so report
    /// whether its picture is here and can be sent again instead.
    fn select(&self, id: &str) -> Result<bool, mpsc::error::TrySendError<Action>> {
        let mut selected = self.selected.lock().unwrap();
        self.input.try_send(Action::Story(id.to_owned()))?;
        let newest = self.frames.borrow().seq;
        let (repeated, before) = selected
            .as_ref()
            .map_or((false, newest), |last| (last.id == id, last.before));
        *selected = Some(Selected {
            id: id.to_owned(),
            before,
        });
        Ok(repeated && newest > before)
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
                    Some(Ok(Message::Text(line))) if line.as_str() == "reset" => {
                        if down.is_none() && self.input.try_send(Action::Reset).is_err() { break; }
                    }
                    Some(Ok(Message::Text(line))) if line.as_str().starts_with("story ") => {
                        let Some(id) = story(line.as_str()) else { break; };
                        if down.is_none() {
                            match self.select(id) {
                                Ok(true) => frames.mark_changed(),
                                Ok(false) => {}
                                Err(_) => break,
                            }
                        }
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

    /// Accept a WebSocket from the viewer's own page.
    pub fn upgrade(self: Arc<Self>, mut request: Request<Incoming>, origin: &str) -> Reply {
        let headers = request.headers();
        if headers.get("origin").and_then(|h| h.to_str().ok()) != Some(origin) {
            return empty(403);
        }
        let Some(key) = headers.get("sec-websocket-key") else {
            return empty(400);
        };
        let is = |name: &str, expected: &[u8]| {
            headers
                .get(name)
                .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(expected))
        };
        let upgrade = headers
            .get("connection")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(',')
                    .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
            });
        if !(upgrade && is("upgrade", b"websocket") && is("sec-websocket-version", b"13")) {
            return empty(400);
        }
        let accept = derive_accept_key(key.as_bytes());
        let upgrade = hyper::upgrade::on(&mut request);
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
        let frame = read_frame(&mut src, (960, 576)).unwrap();
        assert_eq!(frame.id, 42);
        assert_eq!((frame.hid, frame.sampled, frame.encoded), (1.5, 2., 2.5));
        let packet = frame.packet();
        assert_eq!(&packet[8..16], &42.0_f64.to_le_bytes());
        assert_eq!(&packet[56..], &[1, 2, 3]);
        assert_eq!(src, &[4]);
        // Only the crop of the stage passes, whatever its size.
        let tall = |crop| {
            let mut data = [720_u32, 1200, 3, 7].map(u32::to_le_bytes).concat();
            data.extend([0; 24]);
            data.extend([1, 2, 3]);
            read_frame(&mut data.as_slice(), crop).is_ok()
        };
        assert!(tall((720, 1200)) && !tall((960, 576)));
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
            assert!(read_frame(&mut data.as_slice(), (960, 576)).is_err());
        }
    }

    #[tokio::test]
    async fn only_a_story_drawn_before_is_sent_again() {
        let (pixels, mut app) = io::pipe().unwrap();
        let (_commands, controls) = io::pipe().unwrap();
        let (source, _ended) = connect(pixels, controls, None, Stage::default());
        let mut frame = [960_u32, 576, 1, 0].map(u32::to_le_bytes).concat();
        frame.extend([0; 25]);
        let mut frames = source.frames.clone();
        // The app starts with the pad and has not drawn the story yet.
        app.write_all(&frame).unwrap();
        frames.changed().await.unwrap();
        assert!(!source.select("a").unwrap());
        assert!(!source.select("a").unwrap());
        app.write_all(&frame).unwrap();
        frames.changed().await.unwrap();
        assert!(source.select("a").unwrap());
        // Another one is drawn anew, unless it looks the same. Then a page
        // that connects later still needs the last frame.
        assert!(!source.select("b").unwrap());
        assert!(source.select("b").unwrap());
    }

    #[tokio::test]
    async fn closing_does_not_wait_for_a_component_that_stopped_reading() {
        let (pixels, _keep) = io::pipe().unwrap();
        let (_full, mut controls) = io::pipe().unwrap();
        // Fill the pipe, as touches would.
        rustix::io::ioctl_fionbio(&controls, true).unwrap();
        while controls.write(&[b'\n'; 4096]).is_ok() {}
        rustix::io::ioctl_fionbio(&controls, false).unwrap();
        let (source, _ended) = connect(pixels, controls, None, Stage::default());
        while source.input.try_send(Action::Reset).is_ok() {}
        std::thread::sleep(Duration::from_millis(50));
        while source.input.try_send(Action::Reset).is_ok() {}
        let closed = tokio::time::timeout(Duration::from_secs(5), source.close());
        assert!(closed.await.is_ok());
    }
}
