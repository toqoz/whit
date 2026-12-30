use super::*;
use crate::testing::Tools;

#[test]
fn finds_the_socket_of_this_name_from_a_process_of_our_group() {
    let tools = Tools::new();
    let dir = tools.path("tmp");
    fs::create_dir(&dir).unwrap();
    // The hash of a name as apksim 1.1.17205650 wrote it.
    let name = "whit_f24bef9d-4bdf-42c4-a52b-0f55a81efd28";
    let ours = format!("ds-abs-{}-262b30fd19919b64.sock", std::process::id());
    let group = rustix::process::getpgid(None)
        .unwrap()
        .as_raw_nonzero()
        .get();
    let find = || mac_socket(&dir, name, group);
    assert!(find().is_err());
    for other in [
        // Another name, another group and no process.
        format!("ds-abs-{}-262b30fd19919b65.sock", std::process::id()),
        "ds-abs-1-262b30fd19919b64.sock".to_owned(),
        "ds-abs-x-262b30fd19919b64.sock".to_owned(),
        format!("ds-abs-{}-262b30fd19919b64.sock", i32::MAX),
    ] {
        fs::write(dir.join(other), "").unwrap();
    }
    let error = find().unwrap_err().to_string();
    assert!(
        error.contains("ds-abs-PID-262b30fd19919b64.sock")
            && error.contains("found 0")
            && error.contains("Android CLI other than 1.1.17205650"),
        "{error}"
    );
    fs::write(dir.join(&ours), "").unwrap();
    assert_eq!(find().unwrap(), dir.join(&ours).to_str().unwrap());
    assert!(mac_socket(&dir, name, group + 1).is_err());
}

#[test]
fn reads_where_an_unresponsive_app_was() {
    let tools = Tools::new();
    tools.write(
        "app.log",
        "12-27 E ActivityManager: ANR in dev.whit.stories\n\
         DROIDSIM-RUN anr process=dev.whit.stories waited_ms=5001 main_top=a.B.c\n\
         DROIDSIM-RUN exit status=3\n",
    );
    assert_eq!(
        unresponsive(&tools.path("app.log")).as_deref(),
        Some("process=dev.whit.stories waited_ms=5001 main_top=a.B.c")
    );
    tools.write("other.log", "DROIDSIM-RUN exit status=3\n");
    assert_eq!(unresponsive(&tools.path("other.log")), None);
}

#[test]
fn the_stage_is_in_the_center_of_the_display() {
    assert_eq!(committed(Stage::default()), [60, 672, 960, 576]);
    assert_eq!(committed(crate::stage::MAX), [0, 0, 1080, 1920]);
    assert_eq!(
        committed(Stage::new(240, 400).unwrap()),
        [180, 360, 720, 1200]
    );
}

#[test]
fn removes_only_the_socket_that_it_found() {
    let tools = Tools::new();
    let path = tools.path("s");
    let name = path.to_str().unwrap();
    tools.write("s", "");
    assert!(Socket::own(name).is_err());
    fs::remove_file(&path).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let socket = Socket::own(name).unwrap();
    assert!(socket.remove() && socket.remove());
    // Keep the first inode in use, so that the next file cannot get it.
    fs::write(tools.path("other"), "").unwrap();
    fs::rename(tools.path("other"), &path).unwrap();
    drop(listener);
    let replaced = !socket.remove();
    assert!(replaced && path.exists());
}

/// A session with a fake `android` command, where the app itself runs here.
#[cfg(target_os = "linux")]
mod session {
    use super::*;
    use crate::{
        Android,
        report::Platform,
        testing::{frame, until_live},
    };
    use std::{
        io::{Read, Write},
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixListener},
        },
    };

    const APKSIM: &str = r#"
echo "$*" > "$TEST/arguments"
echo $$ > "$TEST/app.pid"
cp "$8" "$TEST/profile.json"
[[ $ANDROID_CLI_APKSIM == 1 && $1 == --no-metrics && $2 == apksim && -f $4 && $5 == --instance ]] || exit 1
files="$HOME/.apksim/run/$6/data/data/dev.whit.stories/files"
mkdir -p "$files"
if [[ -f "$TEST/exit" ]]; then echo "renderer failed"; exit 2; fi
echo '[{"id":"button","title":"Button","framework":"Compose"}]' > "$files/stories.json"
cat "$TEST/bounds" > "$files/bounds.new"
mv "$files/bounds.new" "$files/bounds"
exec sleep 30"#;

    fn setup() -> Tools {
        let tools = Tools::new();
        tools.script("android", APKSIM);
        crate::android::apk::tests::fake_build(&tools);
        // Someone else's instance.
        tools.write("home/.apksim/run/another/file", "");
        tools
    }

    fn instances(tools: &Tools) -> Vec<std::ffi::OsString> {
        let entries = fs::read_dir(tools.path("home/.apksim/run")).unwrap();
        entries.map(|entry| entry.unwrap().file_name()).collect()
    }

    async fn launch(tools: &Tools) -> (Ending, bool) {
        let run = async |session: &Session<'_>| {
            crate::android::run(session, Android::Apksim, false).await
        };
        let sources = tools.sources();
        until_live(
            Platform::Android,
            &tools.env,
            false,
            &sources,
            run,
            async || {},
        )
        .await
    }

    #[tokio::test]
    async fn shows_the_app_and_removes_only_its_own_instance() {
        let tools = setup();
        let id = random_hex(18).unwrap();
        tools.write("bounds", format!("60 672 960 576 whit_{id}\n"));
        let address = SocketAddr::from_abstract_name(format!("whit_{id}")).unwrap();
        let listener = UnixListener::bind_addr(&address).unwrap();
        let app = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut token = [0; 33];
            socket.read_exact(&mut token).unwrap();
            socket.write_all(&frame()).unwrap();
            // Closing the preview must hang up, although frames are being read.
            let mut rest = String::new();
            socket.read_to_string(&mut rest).unwrap();
            assert!(rest.is_empty());
            String::from_utf8(token.to_vec()).unwrap()
        });
        let (ending, live) = launch(&tools).await;
        assert!(live && ending.cancelled(), "{:?}", ending.result);
        assert_eq!(
            ending.cleanup,
            Some(Cleanup {
                ok: true,
                retained: false
            })
        );
        assert_eq!(instances(&tools), ["another"]);
        let token = app.join().unwrap();
        assert!(
            tools
                .read("arguments")
                .contains(&format!("--es session {}", token.trim()))
        );
        // The locale and time zone that every runtime gets by default.
        let arguments = tools.read("arguments");
        assert!(
            arguments.ends_with(
                " --es locale en-US --es timezone UTC --ei stageWidth 320 --ei stageHeight 192\n"
            ),
            "{arguments}"
        );
        assert!(tools.read("profile.json").contains(r#""locale":"en-US""#));
        let pid = tools.read("app.pid").trim().parse().unwrap();
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        assert!(rustix::process::test_kill_process(pid).is_err());
    }

    #[tokio::test]
    async fn an_early_exit_or_bad_bounds_publish_nothing_and_clean_up() {
        for (bounds, exit, message) in [
            ("", true, "apksim stopped"),
            (
                "60 672 960 576 ../outside",
                false,
                "unexpected Compose bounds",
            ),
            (
                "0 0 1080 1920 whit_aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                false,
                "unexpected Compose bounds",
            ),
        ] {
            let tools = setup();
            tools.write("bounds", bounds);
            if exit {
                tools.write("exit", "");
            }
            let (ending, live) = launch(&tools).await;
            let error = ending.result.unwrap_err().to_string();
            assert!(!live && error.contains(message), "{error}");
            assert!(ending.cleanup.unwrap().ok);
            assert_eq!(instances(&tools), ["another"]);
        }
    }
}
