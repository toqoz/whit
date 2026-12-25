use crate::{Build, Platform, Settings, platform::Slice};
use anyhow::{Context, Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use cargo_metadata::{Message, MetadataCommand, PackageId};
use std::{
    collections::HashMap,
    env, fs,
    path::Path,
    process::{Command, Stdio},
};

pub(crate) struct Project {
    pub name: String,
    pub settings: Settings,
    pub target_dir: Utf8PathBuf,
    pub roots: HashMap<String, Utf8PathBuf>,
    pub(crate) manifest: Utf8PathBuf,
    id: PackageId,
    workspace: Utf8PathBuf,
}

/// Map each library crate name to its package directory.
fn library_roots(members: &[&cargo_metadata::Package]) -> HashMap<String, Utf8PathBuf> {
    let mut roots = HashMap::new();
    for member in members {
        for lib in &member.targets {
            if lib.is_lib() || lib.is_rlib() || lib.is_cdylib() || lib.is_staticlib() {
                roots.insert(
                    lib.name.replace('-', "_"),
                    member.manifest_path.parent().unwrap().to_owned(),
                );
            }
        }
    }
    roots
}

/// Library roots of the workspace in the current directory, if any.
pub(crate) fn workspace_roots() -> HashMap<String, Utf8PathBuf> {
    MetadataCommand::new()
        .no_deps()
        .exec()
        .map(|w| library_roots(&w.workspace_packages()))
        .unwrap_or_default()
}

impl Project {
    pub fn read(args: &Build) -> Result<Self> {
        let manifest = args
            .manifest_path
            .canonicalize_utf8()
            .with_context(|| format!("opening {}", args.manifest_path))?;
        let mut metadata = MetadataCommand::new();
        metadata
            .current_dir(manifest.parent().unwrap())
            .manifest_path(&manifest)
            .no_deps();
        if args.locked {
            metadata.other_options(vec!["--locked".into()]);
        }
        let workspace = metadata.exec().context("reading Cargo workspace")?;
        let members = workspace.workspace_packages();
        let package = if let Some(name) = &args.package {
            members
                .iter()
                .find(|p| p.name.as_str() == name)
                .copied()
                .with_context(|| format!("no workspace package named {name}"))?
        } else {
            members
                .iter()
                .find(|p| p.manifest_path == manifest)
                .copied()
                .or_else(|| (members.len() == 1).then(|| members[0]))
                .context("select a workspace package with -p NAME")?
        };
        let settings = package
            .metadata
            .get("whit")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .context("invalid [package.metadata.whit]")?
            .unwrap_or_default();
        let roots = library_roots(&members);
        Ok(Self {
            name: package.name.to_string(),
            id: package.id.clone(),
            workspace: workspace.workspace_root.clone(),
            manifest: package.manifest_path.clone(),
            settings,
            roots,
            target_dir: workspace.target_directory.clone(),
        })
    }

    pub fn compile(&self, args: &Build, slice: &Slice, scratch: &Utf8Path) -> Result<Utf8PathBuf> {
        let command = |subcommand: &str| {
            let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            cargo
                .current_dir(self.manifest.parent().unwrap())
                .arg(subcommand);
            if args.platform.is_apple() && env::var_os("XCODE_VERSION_ACTUAL").is_some() {
                crate::xcode::clean_environment(&mut cargo, args.platform);
            }
            slice.configure(&mut cargo);
            cargo
        };
        let mut cargo = command("rustc");
        cargo
            .args([
                "--lib",
                "--message-format=json-render-diagnostics",
                "--manifest-path",
            ])
            .arg(&self.manifest)
            .arg(if args.platform.is_apple() {
                "--crate-type=staticlib"
            } else {
                "--crate-type=cdylib"
            });
        let symbols = args.release && (slice.elf() || matches!(slice, Slice::Apple(_)));
        if args.release {
            cargo.arg("--release");
            configure_release(
                &mut cargo,
                command("check"),
                scratch,
                &self.workspace,
                symbols,
            )?;
        }
        if args.locked {
            cargo.arg("--locked");
        }
        if !args.features.is_empty() {
            cargo.arg("--features").arg(args.features.join(","));
        }
        if args.all_features {
            cargo.arg("--all-features");
        }
        if args.no_default_features {
            cargo.arg("--no-default-features");
        }
        // UniFFI and the symbol archive both need an unstripped snapshot.
        // Apple builds get their UUID when Xcode links the final image.
        let keep_symbols = symbols || !args.no_bindings;
        if keep_symbols || args.platform == Platform::Android {
            cargo.arg("--");
            if keep_symbols {
                cargo.arg("-Cstrip=none");
            }
            if slice.elf() && (args.release || args.platform == Platform::Android) {
                cargo.arg("-Clink-arg=-Wl,--build-id=sha1");
            }
            if args.platform == Platform::Android {
                cargo.arg("-Clink-arg=-Wl,-z,max-page-size=16384");
            }
        }
        let output = cargo
            .stderr(Stdio::inherit())
            .output()
            .context("launching cargo rustc")?;
        ensure!(
            output.status.success(),
            "cargo rustc failed ({})",
            output.status
        );
        let mut library = None;
        for message in Message::parse_stream(output.stdout.as_slice()) {
            if let Message::CompilerArtifact(artifact) = message?
                && artifact.package_id == self.id
                && (artifact.target.is_cdylib() || artifact.target.is_staticlib())
            {
                library = artifact
                    .filenames
                    .into_iter()
                    .find(|path| path.extension() == Some(slice.extension()));
            }
        }
        let path = library.context("Cargo did not report a matching native library")?;
        // Work on an immutable copy. Cargo may reuse its output path for a different feature set.
        let dir = scratch.join(slice.label());
        fs::create_dir(&dir)?;
        let copy = dir.join(path.file_name().context("missing library filename")?);
        fs::copy(&path, &copy).with_context(|| format!("staging {path}"))?;
        Ok(copy)
    }
}

// Cargo selects one source of rustflags per target. Setting RUSTFLAGS blindly
// drops configuration, and `cargo rustc --` only affects the final crate.
// Ask Cargo for the effective flags through its stable build-script interface.
// This isolated check shares the component's cwd, toolchain, wrappers and
// target. Its temporary, dependency-free manifest keeps the check offline.
fn configure_release(
    cargo: &mut Command,
    mut check: Command,
    scratch: &Utf8Path,
    workspace: &Utf8Path,
    symbols: bool,
) -> Result<()> {
    let probe = tempfile::tempdir_in(scratch)?;
    let root = probe.path().canonicalize()?;
    // Copy only the workspace debug setting into the probe. Cargo then
    // resolves its precedence against .cargo/config.toml and the environment.
    let manifest: toml::Table = toml::from_str(&fs::read_to_string(workspace.join("Cargo.toml"))?)?;
    let debug = manifest
        .get("profile")
        .and_then(|table| table.get("release"))
        .and_then(|release| release.get("debug"))
        .map_or_else(|| "false".to_owned(), ToString::to_string);
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[workspace]
[package]
name = "whit-release-flags"
version = "0.0.0"
edition = "2021"
[lib]
path = "lib.rs"
[profile.release]
debug = {debug}
"#
        ),
    )?;
    fs::write(
        root.join("lib.rs"),
        "//! Reads the active target flags.\n#![no_std]\n",
    )?;
    fs::write(
        root.join("build.rs"),
        r#"//! Capture the environment Cargo provides to build scripts.
fn main() {
    std::fs::write("flags", std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap()).unwrap();
    std::fs::write("debug", std::env::var("DEBUG").unwrap()).unwrap();
}"#,
    )?;
    let status = check
        .args(["--quiet", "--offline", "--release", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(root.join("target"))
        .status()
        .context("reading Cargo target rustflags")?;
    ensure!(
        status.success(),
        "reading Cargo target rustflags failed ({status})"
    );

    let checkout = workspace
        .ancestors()
        .find(|dir| dir.join(".git").exists() || dir.join("vendor/whit/Cargo.toml").is_file())
        .unwrap_or(workspace);
    // CARGO_HOME is an optional input to Cargo. A relative value uses the
    // component's working directory, not the temporary build script's.
    let cwd = check
        .get_current_dir()
        .context("locating the component directory")?;
    let home = match env::var_os("CARGO_HOME").filter(|p| !p.is_empty()) {
        Some(path) => cwd.join(path),
        None => env::home_dir()
            .context("locating the Cargo home")?
            .join(".cargo"),
    };
    let mut flags = vec![remap(checkout.as_std_path(), "/workspace")?];
    for (cache, dest) in [("registry/src", "/registry"), ("git/checkouts", "/git")] {
        let path = home.join(cache);
        flags.push(remap(&path, dest)?);
        // Git checkouts can retain the alias while path dependencies use
        // the resolved path. A clean build may not have a cache yet.
        if let Ok(real) = path.canonicalize()
            && real != path
        {
            flags.push(remap(&real, dest)?);
        }
    }
    // The last matching mapping wins. Preserve explicit user remaps.
    let previous = fs::read_to_string(root.join("flags"))?;
    if !previous.is_empty() {
        flags.push(previous);
    }
    cargo.env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    // Keep richer profiles. Include the line tables in the library itself
    // so the final Xcode link and copied ELF files need no Cargo intermediates.
    if symbols {
        if fs::read_to_string(root.join("debug"))? == "false" {
            cargo.env("CARGO_PROFILE_RELEASE_DEBUG", "line-tables-only");
        }
        cargo.env("CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO", "off");
    }
    Ok(())
}

fn remap(source: &Path, destination: &str) -> Result<String> {
    let path = source.to_str().context("non-UTF-8 source path")?;
    ensure!(
        !path.contains('\x1f'),
        "source path cannot be represented in CARGO_ENCODED_RUSTFLAGS"
    );
    Ok(format!("--remap-path-prefix={path}={destination}"))
}
