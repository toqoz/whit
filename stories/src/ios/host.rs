//! The Mac process that reads the Simulator's display and sends touches.
use super::phone::digest;
use crate::process::{Cancel, Env, capture};
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const FLAGS: [&str; 14] = [
    "-fobjc-arc",
    "-O2",
    "-Wall",
    "-framework",
    "AppKit",
    "-framework",
    "Foundation",
    "-framework",
    "IOSurface",
    "-framework",
    "CoreGraphics",
    "-framework",
    "CoreFoundation",
    "-lz",
];

/// Return the host for these exact inputs, compiling it at most once per
/// directory. The caller owns `dir`.
pub async fn build(
    env: &Env,
    cancel: &Cancel,
    sources: &Path,
    dir: &Path,
    toolchain: &[&str],
    extra: &[&str],
) -> Result<PathBuf> {
    let flags = [&FLAGS[..], extra].concat();
    let key = digest(
        sources,
        &["Host.m", "Live.h"],
        &[toolchain, &flags].concat(),
    )?;
    let path = dir.join(format!("host-{key}"));
    if !path.is_file() {
        forget(dir)?;
        // An interrupted build never gets the final name.
        let partial = dir.join("host-partial");
        let mut command = env.command("xcrun");
        command
            .args(["--sdk", "macosx", "clang"])
            .args(&flags)
            .args(["Host.m", "-o"])
            .arg(&partial)
            .current_dir(sources);
        let compile = async { Ok(capture(command, Duration::from_secs(180)).await?) };
        cancel
            .guard(compile)
            .await
            .context("compiling the Mac host")?;
        fs::rename(partial, &path)?;
    }
    Ok(path)
}

pub fn forget(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().as_encoded_bytes().starts_with(b"host-") {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
