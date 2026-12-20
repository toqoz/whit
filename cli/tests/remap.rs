use std::{env, fs, path::Path, process::Command};

fn dependency(path: &Path, name: &str) {
    fs::create_dir_all(path.join("src")).unwrap();
    fs::write(
        path.join("Cargo.toml"),
        format!("[package]\nname='{name}'\nversion='1.0.0'\nedition='2024'\n"),
    )
    .unwrap();
    fs::write(
        path.join("src/lib.rs"),
        "//! Test dependency.\n/// Source file.\npub const LOCATION: &str = file!();",
    )
    .unwrap();
}

#[test]
fn release_remaps_path_and_registry_dependencies_without_losing_cargo_flags() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let checkout = root.join("private checkout");
    let user = root.join("private user");
    let home = user.join(".cargo");
    let core = checkout.join("core");
    let out = tmp.path().join("output");
    fs::create_dir_all(core.join("src")).unwrap();
    fs::create_dir_all(core.join(".cargo")).unwrap();
    dependency(&checkout.join("vendor/whit"), "local");
    dependency(&home.join("registry/src/index/third-1.0.0"), "third");
    dependency(&home.join("git/checkouts/example-123/abcdef0"), "git_dep");
    fs::write(
        core.join("Cargo.toml"),
        r#"
[package]
name = "app"
version = "1.0.0"
edition = "2024"

[dependencies]
local = { path = "../vendor/whit" }
third = { path = "../../private user/.cargo/registry/src/index/third-1.0.0" }
git_dep = { path = "../../private user/.cargo/git/checkouts/example-123/abcdef0" }

[profile.release]
strip = true
"#,
    )
    .unwrap();
    fs::write(
        core.join("src/lib.rs"),
        r#"
        //! Test component.
        /// Exported test value.
        #[unsafe(no_mangle)]
        pub extern "C" fn paths() -> *const u8 { local::LOCATION.as_ptr() }
        /// Exported test value.
        #[unsafe(no_mangle)]
        pub extern "C" fn registry() -> *const u8 { third::LOCATION.as_ptr() }
        /// Exported test value.
        #[unsafe(no_mangle)]
        pub extern "C" fn git_path() -> *const u8 { git_dep::LOCATION.as_ptr() }
        /// Exported test value.
        #[unsafe(no_mangle)]
        pub extern "C" fn flags() -> *const u8 {
            if cfg!(encoded) { return c"encoded-won".as_ptr().cast(); }
            if cfg!(inherited) { return c"inherited-won".as_ptr().cast(); }
            if cfg!(target_flag) { return c"target-won".as_ptr().cast(); }
            if cfg!(fallback) { return c"build-won".as_ptr().cast(); }
            c"missing-flags".as_ptr().cast()
        }
    "#,
    )
    .unwrap();
    fs::write(
        core.join(".cargo/config.toml"),
        r#"
[build]
rustflags = "--cfg fallback"
[target.'cfg(all())']
rustflags = ["--cfg", "target_flag"]
"#,
    )
    .unwrap();

    // Verify that the CLI does not replace the project's existing wrapper.
    #[cfg(unix)]
    let wrapper = {
        use std::os::unix::fs::PermissionsExt;
        let script = root.join("compiler wrapper");
        fs::write(
            &script,
            "#!/bin/sh\necho \"$@\" >> \"$WRAPPER_LOG\"\nexec \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script
    };
    let build = |release: bool, cargo_home: Option<&Path>, flags: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_whit"));
        cmd.current_dir(&core)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .envs(flags.iter().copied())
            .env_remove("CARGO_HOME")
            .env("CARGO", env!("CARGO"))
            .env("CARGO_TARGET_DIR", tmp.path().join("target"))
            .env("CARGO_NET_OFFLINE", "true")
            .args(["build", "host", "--no-bindings", "--out-dir"])
            .arg(&out);
        if let Some(dir) = cargo_home {
            cmd.env("CARGO_HOME", dir);
        }
        #[cfg(unix)]
        if env::var_os("RUSTUP_HOME").is_none() {
            cmd.env("RUSTUP_HOME", env::home_dir().unwrap().join(".rustup"));
        }
        #[cfg(unix)]
        cmd.env("HOME", &user)
            .env("RUSTC_WRAPPER", &wrapper)
            .env("WRAPPER_LOG", root.join("invocations"));
        if release {
            cmd.arg("--release");
        }
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let path = out.join("lib").join(format!(
            "{}app{}",
            env::consts::DLL_PREFIX,
            env::consts::DLL_SUFFIX
        ));
        String::from_utf8_lossy(&fs::read(path).unwrap()).replace('\\', "/")
    };
    let debug = build(false, Some(&home), &[]);
    assert!(debug.contains("private checkout/vendor/whit"));
    assert!(debug.contains("private user/.cargo/registry"));
    assert!(debug.contains("private user/.cargo/git"));
    let check_paths = |release: &str| {
        assert!(!release.contains("private checkout"));
        assert!(!release.contains("private user"));
        assert!(release.contains("/workspace/vendor/whit/src/lib.rs"));
        assert!(release.contains("/registry/index/third-1.0.0/src/lib.rs"));
        assert!(release.contains("/git/example-123/abcdef0/src/lib.rs"));
    };
    #[cfg(unix)]
    {
        // Call Cargo directly. A rustup proxy may set CARGO_HOME itself.
        check_paths(&build(true, None, &[]));
        check_paths(&build(true, Some(Path::new("")), &[]));
        let alias = root.join("linked cargo");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        check_paths(&build(true, Some(&alias), &[]));
    }
    let relative = Path::new("../../private user/.cargo");
    check_paths(&build(true, Some(relative), &[]));
    for (flags, expected) in [
        (vec![], "target-won"),
        (vec![("RUSTFLAGS", "--cfg inherited")], "inherited-won"),
        (
            vec![
                ("CARGO_ENCODED_RUSTFLAGS", "--cfg\x1fencoded"),
                ("RUSTFLAGS", "--cfg inherited"),
            ],
            "encoded-won",
        ),
    ] {
        let release = build(true, Some(&home), &flags);
        assert!(release.contains(expected));
        check_paths(&release);
    }
    fs::write(
        core.join(".cargo/config.toml"),
        "[build]\nrustflags='--cfg fallback -Dmissing-docs'\n",
    )
    .unwrap();
    assert!(build(true, Some(&home), &[]).contains("build-won"));
    #[cfg(unix)]
    assert!(
        fs::read_to_string(root.join("invocations"))
            .unwrap()
            .lines()
            .any(|line| line.contains("--crate-name third ")
                && line.contains("--remap-path-prefix="))
    );
}
