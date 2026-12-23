//! Identify the actual object slice. A filename, app version or Git ref
//! never establishes that a file came from the build in the log.
use addr2line::Context;
use anyhow::{Context as _, Result, ensure};
use gimli::{Dwarf, EndianRcSlice, RunTimeEndian};
use object::read::macho::{FatArch, MachOFatFile32, MachOFatFile64};
use object::{
    Architecture, FileKind, Object, ObjectSection, ObjectSymbol, SectionKind, SymbolKind,
};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

struct Lines {
    dwarf: Context<EndianRcSlice<RunTimeEndian>>,
    functions: BTreeMap<u64, (u64, String)>,
    code: Vec<(u64, u64)>,
}

impl Lines {
    // Line tables alone can omit function names. Never guess the nearest
    // symbol across a gap or infer an extent for a zero-size symbol.
    fn function(&self, pc: u64) -> Option<String> {
        let (&start, (size, name)) = self.functions.range(..=pc).next_back()?;
        (pc - start < *size).then(|| {
            addr2line::demangle_auto(Cow::Borrowed(name), None).replace(char::is_control, " ")
        })
    }
}

fn key(obj: &object::File<'_>) -> Result<Option<String>> {
    let arch = match obj.architecture() {
        Architecture::X86_64 => "x86_64",
        Architecture::I386 => "x86",
        Architecture::Aarch64 => "aarch64",
        Architecture::Arm => "arm",
        _ => return Ok(None),
    };
    let uuid = obj.mach_uuid()?;
    let (format, id) = if let Some(bytes) = &uuid {
        ("macho", &bytes[..])
    } else if let Some(bytes) = obj.build_id()? {
        ("elf", bytes)
    } else {
        return Ok(None);
    };
    if id.len() > 64 || id.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
    Ok(Some(format!("{format} {hex} {arch}")))
}

// A universal Mach-O can contain multiple CPU slices, each with its own UUID.
fn slices(bytes: &[u8]) -> Result<Vec<&[u8]>> {
    fn fat<'a>(data: &'a [u8], arches: &[impl FatArch]) -> Result<Vec<&'a [u8]>> {
        arches.iter().map(|a| Ok(a.data(data)?)).collect()
    }
    match FileKind::parse(bytes)? {
        FileKind::MachOFat32 => fat(bytes, MachOFatFile32::parse(bytes)?.arches()),
        FileKind::MachOFat64 => fat(bytes, MachOFatFile64::parse(bytes)?.arches()),
        _ => Ok(vec![bytes]),
    }
}

// Validate the whole file before indexing any of its slices. A bad fat
// binary must not leave entries behind when the scanner skips it.
fn candidates(bytes: &[u8]) -> Result<Vec<(String, &[u8])>> {
    let mut candidates = Vec::new();
    let images = slices(bytes)?;
    ensure!(!images.is_empty(), "empty universal binary");
    for data in images {
        let obj = object::File::parse(data)?;
        if let Some(id) = key(&obj)?
            && let Some(lines) = obj.section_by_name(".debug_line")
        {
            ensure!(!lines.data()?.is_empty(), "empty DWARF line table");
            candidates.push((id, data));
        }
    }
    Ok(candidates)
}

// Recheck the ID and architecture on the bytes used to read DWARF. A build
// may have replaced an indexed file, or packed it into a universal binary.
fn selected<'a>(bytes: &'a [u8], wanted: &str) -> Result<&'a [u8]> {
    let mut matches = candidates(bytes)?
        .into_iter()
        .filter_map(|(id, data)| (id == wanted).then_some(data));
    let first = matches
        .next()
        .context("symbol file changed after indexing")?;
    ensure!(
        matches.all(|data| data == first),
        "ambiguous symbols for {wanted}"
    );
    Ok(first)
}

fn load(data: &[u8]) -> Result<Lines> {
    let obj = object::File::parse(data)?;
    let endian = if obj.is_little_endian() {
        RunTimeEndian::Little
    } else {
        RunTimeEndian::Big
    };
    let dwarf = Dwarf::load(|id| -> Result<_> {
        let bytes = obj
            .section_by_name(id.name())
            .map(|s| s.uncompressed_data())
            .transpose()?
            .unwrap_or_default();
        Ok(EndianRcSlice::new(bytes.into(), endian))
    })?;
    let functions = obj
        .symbols()
        .filter(|s| s.kind() == SymbolKind::Text && s.is_definition() && s.size() != 0)
        .filter_map(|s| {
            let name = s.name().ok().filter(|s| !s.is_empty())?;
            Some((s.address(), (s.size(), name.to_owned())))
        })
        .collect();
    Ok(Lines {
        dwarf: Context::from_dwarf(dwarf)?,
        functions,
        code: obj
            .sections()
            .filter(|s| s.kind() == SectionKind::Text)
            .map(|s| (s.address(), s.size()))
            .collect(),
    })
}

#[derive(Default)]
pub(super) struct Images {
    paths: BTreeMap<String, BTreeSet<PathBuf>>,
    loaded: BTreeMap<String, Lines>,
    warnings: usize,
}

impl Images {
    pub(super) fn warnings(&self) -> usize {
        self.warnings
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.paths.contains_key(id)
    }

    fn warn(&mut self, path: &Path, err: impl std::fmt::Display) {
        self.warnings += 1;
        eprintln!("whit: warning: skipping {}: {err:#}", path.display());
    }

    pub(super) fn scan(&mut self, root: &Path) -> Result<()> {
        let root = root.canonicalize()?;
        let mut pending = Vec::new();
        self.visit(&root, true, &mut pending)?;
        while let Some(path) = pending.pop() {
            if let Err(err) = self.visit(&path, false, &mut pending) {
                self.warn(&path, err);
            }
        }
        Ok(())
    }

    fn visit(&mut self, path: &Path, root: bool, pending: &mut Vec<PathBuf>) -> Result<()> {
        let meta = path.symlink_metadata()?;
        if meta.is_dir() {
            for child in fs::read_dir(path)? {
                match child {
                    Ok(child) => pending.push(child.path()),
                    Err(err) => self.warn(path, err),
                }
            }
            return Ok(());
        }
        if !meta.is_file() {
            ensure!(!root, "expected a regular file or directory");
            return Ok(());
        }

        // Ignore unrelated files (e.g. Info.plist), but surface truncated
        // binaries even if they are too short for object::FileKind.
        let mut file = File::open(path)?;
        let mut header = [0; 16];
        let len = meta.len().min(16) as usize;
        file.read_exact(&mut header[..len])?;
        let binary = header.starts_with(b"\x7fELF")
            || matches!(
                FileKind::parse(&header[..]),
                Ok(FileKind::MachO32
                    | FileKind::MachO64
                    | FileKind::MachOFat32
                    | FileKind::MachOFat64)
            );
        if !binary {
            let expected = root
                || path.extension().is_some_and(|ext| ext == "so")
                || path.parent().is_some_and(|dir| dir.ends_with("DWARF"));
            ensure!(!expected, "expected ELF or Mach-O symbols");
            return Ok(());
        }
        let mut bytes = header[..len].to_vec();
        file.read_to_end(&mut bytes)?;
        let entries = candidates(&bytes)?;
        ensure!(!root || !entries.is_empty(), "no usable symbols in file");
        for (id, _) in entries {
            self.paths.entry(id).or_default().insert(path.to_owned());
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            !self.paths.is_empty(),
            "no usable symbols found (need an ELF build ID or Mach-O UUID and DWARF line tables)"
        );
        Ok(())
    }

    fn context(&mut self, id: &str) -> Result<&Lines> {
        fn read(path: &Path) -> Result<Vec<u8>> {
            ensure!(
                path.symlink_metadata()?.is_file(),
                "symbol file changed after indexing"
            );
            Ok(fs::read(path)?)
        }

        if !self.loaded.contains_key(id) {
            let paths = self
                .paths
                .get(id)
                .with_context(|| format!("no matching symbols for {id}"))?;
            let mut copies = paths.iter();
            let path = copies.next().unwrap();
            let bytes = read(path).with_context(|| format!("reading {}", path.display()))?;
            let data =
                selected(&bytes, id).with_context(|| format!("loading {}", path.display()))?;
            // Compare just this image. The same bytes may appear both as a
            // standalone dSYM and as a slice of a universal dSYM.
            for copy in copies {
                let other = read(copy).with_context(|| format!("reading {}", copy.display()))?;
                let candidate =
                    selected(&other, id).with_context(|| format!("loading {}", copy.display()))?;
                ensure!(data == candidate, "ambiguous symbols for {id}: {paths:?}");
            }
            let lines = load(data).with_context(|| format!("loading {}", path.display()))?;
            eprintln!("whit: {id} -> {}", path.display());
            self.loaded.insert(id.to_owned(), lines);
        }
        Ok(&self.loaded[id])
    }

    pub(super) fn resolve(&mut self, id: &str, pc: u64) -> Result<Option<String>> {
        let image = self.context(id)?;
        let mut frames = image.dwarf.find_frames(pc).skip_all_loads()?;
        let mut lines = Vec::new();
        let mut named = false;
        while let Some(frame) = frames.next()? {
            let mut text = frame
                .function
                .as_ref()
                .map(|f| f.demangle())
                .transpose()?
                .unwrap_or_default()
                .into_owned();
            named |= !text.is_empty();
            if let Some(location) = frame.location
                && let Some(file) = location.file
                && let Some(line) = location.line
            {
                if !text.is_empty() {
                    text.push_str(" at ");
                }
                text.push_str(&format!("{file}:{line}"));
            }
            if !text.is_empty() {
                lines.push(text.replace(char::is_control, " "));
            }
        }
        if !named && let Some(function) = image.function(pc) {
            if let Some(outer) = lines.last_mut() {
                *outer = format!("{function} at {outer}");
            } else {
                lines.push(function);
            }
        }
        if lines.is_empty() {
            // A dSYM can describe executable code without a name or line
            // table for every address. Never excuse an arbitrary PC as a gap.
            ensure!(
                image
                    .code
                    .iter()
                    .any(|&(start, size)| pc.wrapping_sub(start) < size),
                "PC {pc:#x} outside the code sections of {id}"
            );
            return Ok(None);
        }
        Ok(Some(lines.join(" <- ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_children_warn_but_explicit_input_fails() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let child = dir.path().join("App.dSYM/Contents/Resources/DWARF");
        fs::create_dir_all(&child)?;
        fs::write(dir.path().join("Info.plist"), b"metadata")?;
        fs::write(dir.path().join("empty.so"), b"")?;
        fs::write(child.join("App"), b"\xcf\xfa\xed\xfe")?;
        let truncated = dir.path().join("renamed");
        fs::write(&truncated, b"\x7fELF")?;
        let mut images = Images::default();
        images.scan(dir.path())?;
        assert_eq!(images.warnings(), 3);
        assert!(images.scan(&truncated).is_err());
        assert!(images.scan(&dir.path().join("missing")).is_err());
        assert_eq!(images.warnings(), 3);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_follow_symlinks_selected_as_roots() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let child = dir.path().join("symbols");
        let other = dir.path().join("other");
        fs::create_dir(&child)?;
        fs::create_dir(&other)?;
        fs::write(child.join("first.so"), b"")?;
        fs::write(other.join("second.so"), b"")?;
        std::os::unix::fs::symlink(other, child.join("nested"))?;
        std::os::unix::fs::symlink(&child, dir.path().join("latest"))?;
        let mut images = Images::default();
        images.scan(&dir.path().join("latest"))?;
        assert_eq!(images.warnings(), 1);
        Ok(())
    }
}
