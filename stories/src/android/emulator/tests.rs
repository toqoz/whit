use super::*;
use crate::{
    Android,
    report::Platform,
    testing::{Tools, count, frame, until_live},
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixListener,
};

const AVDMANAGER: &str = r#"
[[ "$1 $2 $3 $5 $7 $9" == "create avd -n -k -d -p" && "$(cat)" == no ]] || exit 1
mkdir -p "${10}"
printf 'hw.lcd.width = 1080\nhw.ramSize=2048\n' > "${10}/config.ini"
echo "$4" > "$TEST/avd""#;

const EMULATOR: &str = r#"
echo $$ > "$TEST/emulator.pid"
if [[ -f "$TEST/quit" ]]; then echo "no acceleration"; exit 1; fi
grep -qx 'hw.lcd.width=1008' "$ANDROID_AVD_HOME/$2.avd/config.ini"
echo "$ANDROID_AVD_HOME" > "$TEST/avds"
echo "emulator-$4" > "$TEST/serial"
exec sleep 30"#;

const ADB: &str = r#"
if [[ $1 == devices ]]; then
    echo "List of devices attached"
    if [[ -f "$TEST/serial" ]] && kill -0 "$(cat "$TEST/emulator.pid")" 2> /dev/null; then
        printf '%s\tdevice\n' "$(cat "$TEST/serial")"
    fi
    exit
fi
[[ $1 == -s && $2 == "$(cat "$TEST/serial")" ]] || exit 1
shift 2
echo "$*" >> "$TEST/calls"
case "$*" in
    "shell getprop sys.boot_completed") echo 1 ;;
    "shell getprop ro.boot.qemu.avd_name") cat "$TEST/avd" ;;
    "install -t "*) [[ -f $3 ]] || exit 1 ;;
    *files/bounds) echo "24 264 960 576 whit_aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa" ;;
    *files/stories.json) echo '[{"id":"button","title":"Button","framework":"Compose"}]' ;;
    *files/contacts.csv) echo contact ;;
    "forward --no-rebind localfilesystem:"*)
        [[ $4 == localabstract:whit_* ]] || exit 1
        ln -s "$TEST/app.sock" "${3#localfilesystem:}" ;;
esac"#;

fn setup() -> Tools {
    let mut tools = Tools::new();
    tools.script("sdk/cmdline-tools/latest/bin/avdmanager", AVDMANAGER);
    tools.script("sdk/platform-tools/adb", ADB);
    tools.script("sdk/emulator/emulator", EMULATOR);
    tools.env.set("ANDROID_HOME", tools.path("sdk"));
    crate::android::apk::tests::fake_build(&tools);
    tools
}

/// The app's side of the socket. Each connection either sends a frame and
/// waits for the end, or closes at once. Returns the tokens it was given.
fn app(tools: &Tools, connections: &'static [bool]) -> std::thread::JoinHandle<Vec<String>> {
    let listener = UnixListener::bind(tools.path("app.sock")).unwrap();
    std::thread::spawn(move || {
        let mut tokens = vec![];
        for visible in connections {
            let mut socket = BufReader::new(listener.accept().unwrap().0);
            let mut token = String::new();
            socket.read_line(&mut token).unwrap();
            tokens.push(token.trim().to_owned());
            if *visible {
                socket.get_mut().write_all(&frame()).unwrap();
                assert_eq!(socket.read_to_end(&mut vec![]).unwrap(), 0);
            }
        }
        tokens
    })
}

async fn launch(tools: &Tools) -> (Ending, bool) {
    tools.calls();
    let run =
        async |session: &Session<'_>| crate::android::run(session, Android::Emulator, false).await;
    let sources = tools.sources();
    until_live(
        Platform::Android,
        &tools.env,
        true,
        &sources,
        run,
        async || {},
    )
    .await
}

fn assert_clean(tools: &Tools, ending: &Ending) {
    assert_eq!(
        ending.cleanup,
        Some(Cleanup {
            ok: true,
            retained: false
        })
    );
    let pid = tools.read("emulator.pid").trim().parse().unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    assert!(rustix::process::test_kill_process(pid).is_err());
    let avds = tools.read("avds");
    assert!(avds.is_empty() || !Path::new(avds.trim()).exists());
}

#[tokio::test]
async fn shows_the_app_on_a_device_that_it_removes() {
    let tools = setup();
    let app = app(&tools, &[true]);
    let (ending, live) = launch(&tools).await;
    assert!(live && ending.cancelled(), "{:?}", ending.result);
    assert_eq!(ending.trace.contacts, "contact");
    assert_clean(&tools, &ending);
    let calls = tools.read("calls");
    assert!(
        calls.contains(&format!("--es session {} ", app.join().unwrap()[0])),
        "{calls}"
    );
    assert!(calls.contains("--ez recreate false") && calls.contains("forward --remove"));
    assert!(
        calls.contains("--es locale en-US --es timezone UTC"),
        "{calls}"
    );
    assert!(
        calls.contains("--ei stageWidth 320 --ei stageHeight 192"),
        "{calls}"
    );
    assert!(
        calls.contains("wm size 1008x1104") && calls.contains("wm density 480"),
        "{calls}"
    );
}

#[tokio::test]
async fn starts_the_app_once_more_if_it_was_lost_before_a_frame() {
    for (connections, shown) in [(&[false, true], true), (&[false, false], false)] {
        let tools = setup();
        let app = app(&tools, connections);
        let (ending, live) = launch(&tools).await;
        assert_eq!(live, shown, "{:?}", ending.result);
        assert_clean(&tools, &ending);
        let tokens = app.join().unwrap();
        assert_ne!(tokens[0], tokens[1]);
        let calls = tools.read("calls");
        assert_eq!(calls.matches("am start").count(), 2);
        assert_eq!(
            calls.matches("forward --no-rebind").count(),
            calls.matches("forward --remove").count()
        );
        assert_eq!(count(&tools.calls(), "install"), 1);
    }
}

#[tokio::test]
async fn a_failed_boot_or_a_foreign_emulator_never_gets_the_app() {
    let tools = setup();
    tools.write("quit", "");
    let (ending, live) = launch(&tools).await;
    assert!(
        !live
            && ending
                .result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("quit during")
    );
    assert_clean(&tools, &ending);

    let tools = setup();
    tools.script(
        "sdk/platform-tools/adb",
        &ADB.replace(r#"cat "$TEST/avd""#, "echo another"),
    );
    let (ending, live) = launch(&tools).await;
    assert!(
        !live
            && ending
                .result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("another emulator")
    );
    assert_clean(&tools, &ending);
    assert_eq!(count(&tools.calls(), "install"), 0);
}

#[test]
fn the_display_fits_the_stage() {
    assert_eq!(display(Stage::default()), (1008, 1104));
    assert_eq!(display(crate::stage::MAX), (1128, 2448));
    assert_eq!(display(crate::stage::MIN), (1008, 1104));
    assert_eq!(display(Stage::new(100, 400).unwrap()), (1008, 1728));
}
