use super::*;
use crate::{
    bridge,
    process::cancellation,
    viewer::{Viewer, manifest},
};
use std::{
    io::{BufRead, BufReader, Read},
    os::unix::net::UnixStream,
    sync::mpsc,
    thread,
};

#[test]
fn a_drag_must_continue_at_the_same_point_after_recreation() {
    for (contacts, expected) in [
        (
            "5,B,.2,.7,1,1\n5,C,.2,.7,2,1\n5,R,.2,.7,3,1\n6,M,.3,.6,4,1",
            true,
        ),
        ("5,B,.2,.7,1,1\n5,C,.2,.7,2,1\n5,R,.3,.7,3,1", false),
        ("5,C,.2,.7,1,1\n6,R,.2,.7,2,1", false),
        ("5,B,.2,.7,1,1\n6,E,.2,.7,2,1", false),
        ("", false),
    ] {
        let trace = Trace {
            contacts: contacts.into(),
            ..Trace::default()
        };
        assert_eq!(android_recovered(&trace), expected, "{contacts}");
    }
}

#[test]
fn a_lost_redraw_and_a_lost_move_must_both_be_recovered_once() {
    let guest = "B,1,.5,.5\nS,2,.6,.5\nR,3,.6,.5\nD,4,.6,.5\n";
    let host = "Stories omitted move id=8\nStories retry move id=8 after 20ms\n";
    for (guest, host, expected) in [
        (guest.to_owned(), host.to_owned(), true),
        (guest.replace("D,4,.6", "D,4,.7"), host.into(), false),
        (guest.replace("R,3,.6,.5\n", ""), host.into(), false),
        (guest.into(), host.repeat(2), false),
        (guest.into(), host.replace("omitted", "sent"), false),
        (String::new(), String::new(), false),
    ] {
        let trace = Trace {
            guest,
            host,
            ..Trace::default()
        };
        assert_eq!(ios_recovered(&trace), expected);
    }
}

enum Command {
    Touch(Vec<f64>),
    Reset,
    Story(String),
}

/// A stand-in for a native component: only a small colored target. A component
/// other than the pad shows how often it was tapped.
fn component(commands: mpsc::Receiver<Command>, mut pixels: UnixStream) {
    let mut paint = |id: u32, x: f64, y: f64, color: u32| {
        let start = ((y * 576.).round() as u32 - 10) * 960 + (x * 960.).round() as u32 - 10;
        let mut runs = vec![(start, 0)];
        for _ in 0..19 {
            runs.extend([(20, color), (940, 0)]);
        }
        runs.extend([(20, color), (960 * 576 - start - 19 * 960 - 20, 0)]);
        let runs: Vec<u8> = runs
            .iter()
            .flat_map(|(n, color)| [n.to_le_bytes(), color.to_le_bytes()].concat())
            .collect();
        let mut packet = [960, 576, runs.len() as u32 + 4, id]
            .map(u32::to_le_bytes)
            .concat();
        packet.extend([0; 24]);
        packet.extend(b"RLE1");
        packet.extend(runs);
        let _ = pixels.write_all(&packet);
    };
    let pad = "position-pad";
    let (mut story, mut taps) = (pad.to_owned(), 0);
    paint(0, 0.5, 0.5, 0xffff_9f65);
    for command in commands {
        match command {
            Command::Story(id) if id == story => continue,
            Command::Touch(event) => {
                let [phase, x, y, id] = event[..] else {
                    panic!("bad touch")
                };
                let up = phase == 2.;
                if story == pad {
                    paint(id as u32, x, y, if up { 0xff5c_92ff } else { 0xffaf_f045 });
                } else if up {
                    taps += 1;
                    paint(id as u32, 0.5 + 0.1 * f64::from(taps), 0.3, 0xff5c_92ff);
                }
                continue;
            }
            Command::Story(id) => story = id,
            Command::Reset => {}
        }
        taps = 0;
        paint(0, 0.5, if story == pad { 0.5 } else { 0.3 }, 0xffff_9f65);
    }
}

/// Connect a component in the way that each platform does. UIKit takes view
/// commands on a pipe of its own, Android on the same socket as touches.
fn connect(platform: Platform) -> std::sync::Arc<bridge::Source> {
    let (pixels, painted) = UnixStream::pair().unwrap();
    let (controls, touches) = UnixStream::pair().unwrap();
    let (send, commands) = mpsc::channel();
    let lines = send.clone();
    thread::spawn(move || {
        for line in BufReader::new(touches).lines().map_while(Result::ok) {
            let command = match line.strip_prefix("story ") {
                Some(id) => Command::Story(id.to_owned()),
                None if line == "reset" => Command::Reset,
                None => Command::Touch(
                    line.split(' ')
                        .map(|field| field.parse().unwrap())
                        .collect(),
                ),
            };
            lines.send(command).unwrap();
        }
    });
    let view = (platform == Platform::Ios).then(|| {
        let (view, commands) = UnixStream::pair().unwrap();
        thread::spawn(move || {
            let mut commands = BufReader::new(commands);
            let mut kind = [0];
            while commands.read_exact(&mut kind).is_ok() {
                let command = match kind[0] {
                    b'+' => Command::Reset,
                    b'@' => {
                        let mut id = String::new();
                        commands.read_line(&mut id).unwrap();
                        Command::Story(id.trim_end().to_owned())
                    }
                    other => panic!("bad view command {other}"),
                };
                send.send(command).unwrap();
            }
        });
        Box::new(view) as Box<dyn Write + Send>
    });
    thread::spawn(|| component(commands, painted));
    bridge::connect(pixels, controls, view, Default::default()).0
}

/// The real page, server and connections, without a device. Both components
/// deliberately use the same frame numbers, input IDs and colors.
/// A story such as `Rating/empty` belongs to a component.
async fn drive(check: Check<'_>, ios: &[&str], android: &[&str]) -> Result<()> {
    let mut env = Env::current();
    env.set("WHIT_REQUIRE_STORIES", "1");
    let serving = Viewer::serve(&Platform::ALL, Default::default()).await?;
    for (platform, ids) in [(Platform::Ios, ios), (Platform::Android, android)] {
        let ids: Vec<_> = ids
            .iter()
            .map(|id| {
                id.rsplit_once('/')
                    .map_or((None, *id), |(name, id)| (Some(name), id))
            })
            .collect();
        let stories: Vec<_> = ids
            .iter()
            .map(|(_, id)| serde_json::json!({ "id": id, "title": id, "framework": "Test" }))
            .collect();
        let mut stories = manifest(&serde_json::Value::from(stories).to_string())?;
        for (story, (component, _)) in stories.iter_mut().zip(ids) {
            story.component = component.map(String::from);
        }
        serving.viewer.live(platform, connect(platform), stories);
    }
    let (_canceller, cancel) = cancellation();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("smoke.mjs");
    let driver = Driver::install(&env, &cancel, script).await?;
    let screens = env.path("WHIT_STORIES_SCREENS");
    let url = serving.viewer.url();
    driver
        .drive(
            &env,
            &cancel,
            &url,
            &Platform::ALL,
            screens.as_deref(),
            check,
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Node.js, npm, Chrome and network access"]
async fn the_page_works_with_the_sample() {
    // The lists overlap. The script expects one story on each side alone.
    let ios = ["position-pad", "button", "toggle"];
    let android = ["position-pad", "button", "slider"];
    drive(Check::Sample, &ios, &android).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Node.js, npm, Chrome and network access"]
async fn the_page_shows_your_own_components_without_the_pad() {
    // Android has nothing for the story that the page starts with.
    let ios = ["Rating/empty", "Rating/full", "Chip/chip"];
    let android = ["Chip/chip", "Badge/one", "Badge/many"];
    drive(Check::Project, &ios, &android).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Node.js, npm, Chrome and network access"]
async fn the_page_shows_every_state_of_a_single_component() {
    // With one component the page hides the list of components.
    let stories = ["Rating/empty", "Rating/full"];
    drive(Check::Project, &stories, &stories).await.unwrap();
}
