#![cfg(target_os = "linux")]

use object::Object;
use std::{fs, process::Command};

#[test]
fn release_symbols_match_the_built_library_and_do_not_survive_a_debug_build() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let output = root.join("out");
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "sample"
version = "0.1.0"
edition = "2024"
[lib]
path = "sample_frame.rs"
[profile.release]
strip = true
debug = false
"#,
    )
    .unwrap();
    fs::write(
        root.join("sample_frame.rs"),
        "#[unsafe(no_mangle)] pub extern \"C\" fn sample(value: u8) -> u8 { value / 2 }",
    )
    .unwrap();
    let build = |release| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_whit"));
        cmd.current_dir(root)
            .env("CARGO_TARGET_DIR", root.join("target"))
            .env("CARGO_NET_OFFLINE", "true")
            .args(["build", "host", "--no-bindings", "--out-dir", "out"]);
        if release {
            cmd.arg("--release");
        }
        let run = cmd.output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8(run.stdout).unwrap()
    };
    let report = build(true);
    let symbols = fs::read(output.join("symbols/host/libsample.so")).unwrap();
    assert_eq!(symbols, fs::read(output.join("lib/libsample.so")).unwrap());
    assert!(report.contains(&format!("Native libraries  {} bytes", symbols.len())));
    let file = object::File::parse(&*symbols).unwrap();
    assert!(file.build_id().unwrap().is_some());
    assert!(file.section_by_name(".debug_line").is_some());
    assert!(String::from_utf8_lossy(&symbols).contains("sample_frame.rs"));

    build(false);
    assert!(!output.join("symbols").exists());
}
