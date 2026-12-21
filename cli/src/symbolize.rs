//! Offline symbolication. Never take a path or command from the log.
mod images;
use anyhow::{Context, Result, ensure};
use images::Images;
use std::collections::BTreeMap;
use std::env;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["symbols", "auto"])))]
pub(crate) struct Options {
    /// Search a file, dSYM, or directory tree. Repeat for additional locations.
    #[arg(long, value_name = "PATH")]
    symbols: Vec<PathBuf>,
    /// Search ./symbols, local Whit release outputs and ~/.whit/symbols.
    #[arg(long)]
    auto: bool,
    /// Require all frames, including external libraries, and no scan warnings.
    #[arg(long)]
    strict: bool,
}

fn automatic() -> Result<Vec<PathBuf>> {
    let mut roots = vec![env::current_dir()?.join("symbols")];
    if let Some(home) = env::home_dir() {
        roots.push(home.join(".whit/symbols"));
    }
    let target = env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"))
        .join("whit");
    eprintln!("whit: checking {} for release builds", target.display());
    if target.try_exists()? {
        for package in target.read_dir()? {
            let package = package?;
            if package.file_type()?.is_dir() {
                for platform in ["android", "host"] {
                    roots.push(package.path().join(platform).join("release/symbols"));
                }
            }
        }
    }
    roots.sort();
    Ok(roots)
}

pub(crate) fn run(opts: Options) -> Result<()> {
    let mut images = Images::default();
    let roots = if opts.auto {
        automatic()?
    } else {
        opts.symbols
    };
    let mut failed = false;
    for root in roots {
        eprintln!("whit: searching {}", root.display());
        if opts.auto && !root.try_exists()? {
            continue;
        }
        if let Err(reason) = images.scan(&root) {
            failed = true;
            eprintln!("whit: cannot read {}: {reason:#}", root.display());
        }
    }
    if let Err(reason) = images.check() {
        eprintln!("whit: {reason}");
    }
    translate(
        &mut images,
        io::stdin().lock(),
        io::stdout().lock(),
        opts.strict,
    )?;
    ensure!(
        !opts.strict || images.warnings() == 0,
        "symbol scan warnings: {}",
        images.warnings()
    );
    ensure!(!failed, "one or more symbol sources could not be read");
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Role {
    Component,
    External,
}

#[derive(Debug, PartialEq)]
struct Address {
    id: String,
    pc: u64,
}

fn parse(frame: &str) -> Result<(Role, Option<Address>)> {
    if frame == "<unavailable>" || frame.starts_with("<unavailable> ") {
        anyhow::bail!("no frame address or image ID captured")
    }
    let (role, token) = if let Some(token) = frame.strip_prefix("[whit:v2 component ") {
        (Role::Component, token)
    } else if let Some(token) = frame.strip_prefix("[whit:v2 external ") {
        (Role::External, token)
    } else {
        anyhow::bail!("expected a Whit v2 component or external frame")
    };
    let (token, suffix) = token.split_once(']').context("truncated frame")?;
    ensure!(
        suffix.is_empty() || suffix.starts_with(' '),
        "malformed frame suffix"
    );
    if token == "<unavailable>" {
        return Ok((role, None));
    }
    let mut fields = token.split_ascii_whitespace();
    let (Some(format), Some(id), Some(arch), Some(pc), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        anyhow::bail!("malformed frame")
    };
    ensure!(
        matches!(format, "elf" | "macho")
            && (format != "macho" || id.len() == 32)
            && (2..=128).contains(&id.len())
            && id.len().is_multiple_of(2)
            && id.bytes().all(|c| c.is_ascii_hexdigit())
            && !id.bytes().all(|c| c == b'0'),
        "invalid image ID"
    );
    ensure!(
        matches!(arch, "x86" | "x86_64" | "arm" | "aarch64"),
        "invalid architecture"
    );
    let value = pc.strip_prefix("0x").context("missing hexadecimal PC")?;
    ensure!(
        value.len() <= 16 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid PC"
    );
    let pc = u64::from_str_radix(value, 16).context("invalid PC")?;
    let id = format!("{format} {} {arch}", id.to_ascii_lowercase());
    Ok((role, Some(Address { id, pc })))
}

// Preserve Logcat timestamps and the original frame, including unresolved PCs.
// The panic message is untrusted text, even if it contains a frame marker.
fn frame(line: &str) -> Option<Result<&str>> {
    let (prefix, rest) = line.split_once("rust.backtrace ")?;
    if prefix.contains("rust.panic ") || prefix.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(
        rest.split_once(": ")
            .filter(|(number, _)| number.parse::<u32>().is_ok())
            .map(|(_, text)| text)
            .context("invalid or truncated frame header"),
    )
}

fn translate(
    images: &mut Images,
    mut input: impl BufRead,
    mut output: impl Write,
    strict: bool,
) -> Result<()> {
    let (mut total, mut missed) = (0_u64, 0_u64);
    let (mut components, mut recovered) = (0_u64, 0_u64);
    let (mut external, mut missing_external) = (0_u64, 0_u64);
    let mut gaps = 0;
    let mut component_hits = BTreeMap::new();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        if input.read_until(b'\n', &mut bytes)? == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&bytes);
        let line = line.trim_end_matches(['\r', '\n']);
        let Some(text) = frame(line) else {
            output.write_all(&bytes)?;
            continue;
        };
        total += 1;
        let result = text.and_then(|text| {
            // Missing archives are optional only for external images. A
            // matching archive can still have gaps in its source coverage.
            let (role, address) = parse(text)?;
            let Address { id, pc } = match role {
                Role::Component => {
                    components += 1;
                    address.context(
                        "component image ID unavailable (need an ELF Build ID or Mach-O UUID)",
                    )?
                }
                Role::External => {
                    external += 1;
                    if address.as_ref().is_none_or(|a| !images.contains(&a.id)) {
                        missing_external += 1;
                    }
                    address.context("external image ID unavailable")?
                }
            };
            let source = images.resolve(&id, pc)?;
            if role == Role::Component {
                let hit = component_hits.entry(id.clone()).or_insert(false);
                if source.is_some() {
                    *hit = true;
                    recovered += 1;
                } else {
                    gaps += 1;
                }
            }
            if role == Role::External && source.is_none() {
                missing_external += 1;
            }
            source.with_context(|| format!("no source for {id} at {pc:#x}"))
        });
        match result {
            Ok(source) => writeln!(output, "{line} => {source}")?,
            Err(reason) => {
                missed += 1;
                writeln!(output, "{line} [unresolved: {reason:#}]")?;
                eprintln!("whit: frame {total}: {reason:#}");
            }
        }
    }
    ensure!(total > 0, "no Whit backtrace frames on stdin");
    eprintln!("whit: {} of {total} frames resolved", total - missed);
    if components + external > 0 {
        eprintln!(
            "whit: component {recovered}/{components} resolved, {missing_external} external frames without symbols"
        );
    }
    // A frame from a different build must never make another build pass.
    let partial = !strict
        && missed == missing_external + gaps
        && !component_hits.is_empty()
        && component_hits.values().all(|hit| *hit);
    ensure!(
        missed == 0 || partial,
        "{missed} of {total} frames unresolved"
    );
    ensure!(
        external == 0 || components > 0,
        "no component frames in input"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn choose_exactly_one_source() {
        let parse = |args: &[&str]| {
            crate::Cli::try_parse_from(["whit", "symbolize"].iter().chain(args).copied())
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--auto", "--symbols", "dir"]).is_err());
        assert!(parse(&["--strict"]).is_err());
        assert!(parse(&["--auto", "--strict"]).is_ok());
        assert!(parse(&["--auto"]).is_ok());
        assert!(parse(&["--symbols", "dir", "--symbols", "other"]).is_ok());
    }

    #[test]
    fn prefixed_frames_and_untrusted_messages() {
        let line = "10-31 13:17 E Whit: rust.backtrace 7: [whit:v2 component elf AB12 x86_64 0x30f39] <unknown>";
        assert_eq!(
            parse(frame(line).unwrap().unwrap()).unwrap(),
            (
                Role::Component,
                Some(Address {
                    id: "elf ab12 x86_64".into(),
                    pc: 0x30f39
                })
            )
        );
        assert!(frame(&format!("rust.panic message={line}")).is_none());
        assert!(frame("E Whit: rust.backtrace 8:").unwrap().is_err());
        assert!(frame("rust.backtrace bad: …").unwrap().is_err());
        assert_eq!(
            parse("[whit:v2 component macho 0123456789abcdef0123456789abcdef aarch64 0x10] foo")
                .unwrap()
                .0,
            Role::Component
        );
        assert_eq!(
            parse("[whit:v2 external elf aa x86_64 0x30f39]").unwrap().0,
            Role::External
        );
        for bad in [
            "<unknown>",
            "[whit:v2 elf ab x86_64 0x1]",
            "[whit:v2 component macho ab aarch64 0x1]",
            "[whit:v2 component elf abc x86_64 0x1]",
            "[whit:v2 component elf 00 arm 0x1]",
            "[whit:v2 component elf 12 arm 13]",
            "[whit:v2 component elf 12 arm 0x10000000000000000]",
            "[whit:v2 component elf ab arm 0x1",
            "[whit:v2 external <unavailable> extra]",
            "[whit:v2 external <unavailable>]]",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn missing_metadata_is_visible_and_not_guessed() {
        let source = b"raw \xff\n\
            rust.backtrace 0: <unavailable>\r\n\
            rust.backtrace 1: [whit:v2 component <unavailable>] foo\n\
            rust.backtrace 2: [whit:v2 component elf ab arm 0x12] foo\n";
        let mut out = Vec::new();
        let err = translate(&mut Images::default(), &source[..], &mut out, false).unwrap_err();
        assert!(err.to_string().contains("3 of 3 frames unresolved"));
        assert!(out.starts_with(b"raw \xff\n"));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("no frame address or image ID captured"));
        assert!(text.contains("component image ID unavailable"));
        assert!(text.contains("no matching symbols for elf ab arm"));
    }
}
