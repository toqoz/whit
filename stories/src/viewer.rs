//! The page and both previews, on one private loopback address.
use crate::{
    bridge::{Reply, Source, empty},
    report::Platform,
    stage::Stage,
};
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    fs::File,
    io::{self, Read},
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task::JoinHandle};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Story {
    pub id: String,
    title: String,
    framework: String,
    /// Stories of one component share a place in the list.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// Read the stories an app offers, keeping only the fields the page shows.
pub fn manifest(text: &str) -> Result<Vec<Story>> {
    let stories: Vec<Story> = serde_json::from_str(text).context("the story list")?;
    for (i, story) in stories.iter().enumerate() {
        let short = [&story.id, &story.title, &story.framework]
            .iter()
            .all(|field| (1..=48).contains(&field.chars().count()));
        let taken = stories[..i].iter().any(|other| other.id == story.id);
        if !short || taken || !crate::bridge::is_id(&story.id) {
            bail!(
                "invalid story {:?}. An ID is up to 48 lowercase letters, digits and hyphens, \
                 and a title is as short",
                story.id
            );
        }
    }
    Ok(stories)
}

#[derive(Clone, Default)]
enum State {
    #[default]
    Starting,
    Live(Arc<Source>),
    Unavailable,
}

#[derive(Default)]
struct Preview {
    state: State,
    stories: Vec<Story>,
}

pub struct Viewer {
    authority: String,
    prefix: String,
    previews: [Mutex<Preview>; 2],
    page: String,
}

/// The page, with the stage of the session in its style.
fn page_for(stage: Stage) -> String {
    let mut page = include_str!("../web/index.html").to_owned();
    for (name, default, value) in [("width", 320, stage.width), ("height", 192, stage.height)] {
        let declared = format!("--stage-{name}: {default};");
        assert!(
            page.contains(&declared),
            "index.html must declare {declared}"
        );
        page = page.replacen(&declared, &format!("--stage-{name}: {value};"), 1);
    }
    page
}

/// The server stops when this is dropped.
pub struct Serving {
    pub viewer: Arc<Viewer>,
    task: JoinHandle<()>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn random_hex(bytes: usize) -> io::Result<String> {
    let mut data = vec![0; bytes];
    File::open("/dev/urandom")?.read_exact(&mut data)?;
    Ok(data.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Viewer {
    /// Serve the page. Platforms that will not start are unavailable at once.
    pub async fn serve(platforms: &[Platform], stage: Stage) -> io::Result<Serving> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let viewer = Arc::new(Self {
            authority: listener.local_addr()?.to_string(),
            prefix: format!("/{}/", random_hex(16)?),
            previews: Default::default(),
            page: page_for(stage),
        });
        for platform in Platform::ALL {
            if !platforms.contains(&platform) {
                viewer.unavailable(platform);
            }
        }
        let shared = Arc::clone(&viewer);
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                let viewer = Arc::clone(&shared);
                tokio::spawn(async move {
                    let serve = service_fn(move |request| {
                        let reply = viewer.handle(request);
                        async { Ok::<_, Infallible>(reply) }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(socket), serve)
                        .with_upgrades()
                        .await;
                });
            }
        });
        Ok(Serving { viewer, task })
    }

    pub fn url(&self) -> String {
        format!("http://{}{}", self.authority, self.prefix)
    }

    fn preview(&self, platform: Platform) -> std::sync::MutexGuard<'_, Preview> {
        self.previews[platform as usize].lock().unwrap()
    }

    pub fn live(&self, platform: Platform, source: Arc<Source>, stories: Vec<Story>) {
        *self.preview(platform) = Preview {
            state: State::Live(source),
            stories,
        };
    }

    pub fn unavailable(&self, platform: Platform) {
        self.preview(platform).state = State::Unavailable;
    }

    pub fn is_live(&self, platform: Platform) -> bool {
        matches!(self.preview(platform).state, State::Live(_))
    }

    fn json(&self, value: impl Fn(Platform, &Preview) -> Value) -> Reply {
        let fields = Platform::ALL.map(|name| (name.to_string(), value(name, &self.preview(name))));
        let body = Value::Object(fields.into_iter().collect()).to_string();
        page("application/json", body)
    }

    fn handle(&self, request: Request<Incoming>) -> Reply {
        let mut hosts = request.headers().get_all("host").iter();
        if hosts.next().map(|host| host.as_bytes()) != Some(self.authority.as_bytes())
            || hosts.next().is_some()
        {
            return empty(403);
        }
        let Some(path) = request.uri().path().strip_prefix(&self.prefix) else {
            return empty(404);
        };
        if request.method() != hyper::Method::GET {
            return empty(404);
        }
        match path {
            "" => page("text/html", self.page.clone()),
            "app.js" => page("text/javascript", include_str!("../web/app.js")),
            "stories" => self.json(|_, preview| json!(preview.stories)),
            "sessions" => self.json(|platform, preview| match preview.state {
                State::Starting => Value::Null,
                State::Live(_) => {
                    json!(format!("ws://{}{}{platform}", self.authority, self.prefix))
                }
                State::Unavailable => json!(false),
            }),
            _ => {
                let Some(platform) = Platform::ALL.into_iter().find(|name| name.name() == path)
                else {
                    return empty(404);
                };
                let State::Live(source) = self.preview(platform).state.clone() else {
                    return empty(404);
                };
                source.upgrade(request, &format!("http://{}", self.authority))
            }
        }
    }
}

fn page(kind: &str, body: impl Into<Bytes>) -> Reply {
    Response::builder()
        .header("Content-Type", format!("{kind}; charset=utf-8"))
        .header("Cache-Control", "no-store")
        .header("Referrer-Policy", "same-origin")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header(
            "Content-Security-Policy",
            "default-src 'self'; connect-src 'self' ws://127.0.0.1:*; \
             style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; \
             base-uri 'none'; form-action 'none'; object-src 'none'",
        )
        .body(Full::new(body.into()))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_has_the_stage_of_the_session() {
        let page = page_for(Stage::new(240, 400).unwrap());
        assert!(page.contains("--stage-width: 240;") && page.contains("--stage-height: 400;"));
        assert!(page_for(Stage::default()).contains("--stage-width: 320;"));
    }
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    async fn get(viewer: &Viewer, path: &str, headers: &str) -> (u16, String) {
        let mut socket = TcpStream::connect(&viewer.authority).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nConnection: close\r\n{headers}\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).await.unwrap();
        assert!(
            reply.to_lowercase().contains("cache-control: no-store"),
            "{reply}"
        );
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), body.to_owned())
    }

    #[tokio::test]
    async fn sides_start_and_fail_independently_behind_a_private_path() {
        let serving = Viewer::serve(&Platform::ALL, Stage::default())
            .await
            .unwrap();
        let viewer = &serving.viewer;
        let host = format!("Host: {}\r\n", viewer.authority);
        let sessions = format!("{}sessions", viewer.prefix);
        let state = async || {
            let (code, body) = get(viewer, &sessions, &host).await;
            assert_eq!(code, 200);
            serde_json::from_str::<Value>(&body).unwrap()
        };
        assert_eq!(state().await, json!({"ios": null, "android": null}));
        assert_eq!(get(viewer, "/sessions", &host).await.0, 404);
        assert_eq!(
            get(viewer, &sessions, "Host: example.invalid\r\n").await.0,
            403
        );
        assert_eq!(
            get(viewer, &sessions, &format!("{host}Host: evil\r\n"))
                .await
                .0,
            403
        );
        assert!(get(viewer, &viewer.prefix, &host).await.1.contains("Whit"));
        assert!(
            get(viewer, &format!("{}app.js", viewer.prefix), &host)
                .await
                .1
                .contains("WebSocket")
        );

        let (pixels, _keep) = io::pipe().unwrap();
        let (source, _ended) = crate::bridge::connect(pixels, io::sink(), None, Default::default());
        let stories = manifest(
            r#"[{"id":"button","title":"Button","framework":"SwiftUI","path":"/private"}]"#,
        );
        viewer.live(Platform::Ios, source, stories.unwrap());
        let live = format!("ws://{}{}ios", viewer.authority, viewer.prefix);
        assert_eq!(state().await, json!({"ios": live, "android": null}));
        let list = get(viewer, &format!("{}stories", viewer.prefix), &host)
            .await
            .1;
        let button = json!([{"id": "button", "title": "Button", "framework": "SwiftUI"}]);
        assert_eq!(
            serde_json::from_str::<Value>(&list).unwrap(),
            json!({"ios": button, "android": []})
        );

        // Only the page itself may open the socket.
        let socket = format!("{}ios", viewer.prefix);
        let upgrade =
            "Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: AA==\r\n";
        for (origin, code) in [
            ("http://evil.example", 403),
            (&*format!("http://{}", viewer.authority), 400),
        ] {
            // The request above asks to close, so a valid origin stops at 400.
            let headers = format!("{host}{upgrade}Origin: {origin}\r\n");
            assert_eq!(get(viewer, &socket, &headers).await.0, code);
        }
        viewer.unavailable(Platform::Ios);
        assert_eq!(state().await, json!({"ios": false, "android": null}));
        assert_eq!(get(viewer, &socket, &host).await.0, 404);
    }

    #[test]
    fn rejects_malformed_or_ambiguous_lists() {
        let story = json!({"id": "text-field", "title": "Text field", "framework": "SwiftUI"});
        assert_eq!(
            json!(manifest(&json!([story]).to_string()).unwrap()),
            json!([story])
        );
        let with = |key: &str, value: Value| {
            let mut story = story.clone();
            story[key] = value;
            json!([story])
        };
        for bad in [
            json!([story, story]),
            with("id", json!("A")),
            with("id", json!("a\n")),
            with("title", json!("")),
            with("title", json!("x".repeat(49))),
            with("framework", Value::Null),
            story.clone(),
            json!(["button"]),
        ] {
            assert!(manifest(&bad.to_string()).is_err(), "{bad}");
        }
    }
}
