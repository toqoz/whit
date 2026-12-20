//! Identify the actual object slice. A filename, app version or Git ref
//! never establishes that a file came from the build in the log.
use addr2line::Context;
use anyhow::{Context as _, Result, bail, ensure};
use gimli::{Dwarf, EndianRcSlice, RunTimeEndian};
use object::read::macho::{FatArch, MachOFatFile32, MachOFatFile64};
use object::{Architecture, FileKind, Object, ObjectSection, ObjectSymbol, SymbolKind};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

struct Lines {
    dwarf: Context<EndianRcSlice<RunTimeEndian>>,
    functions: BTreeMap<u64, (u64, String)>,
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

fn load(path: &Path, wanted: &str) -> Result<Lines> {
    let bytes = fs::read(path)?;
    for data in slices(&bytes)? {
        let obj = object::File::parse(data)?;
        // Verify again against the bytes from which we read DWARF. A build
        // might have replaced the output since the directory was indexed.
        if key(&obj)?.as_deref() != Some(wanted) {
            continue;
        }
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
        return Ok(Lines {
            dwarf: Context::from_dwarf(dwarf)?,
            functions,
        });
    }
    bail!("symbol file changed after indexing: {}", path.display())
}

#[derive(Default)]
pub(super) struct Images {
    paths: BTreeMap<String, BTreeSet<PathBuf>>,
    loaded: BTreeMap<String, Lines>,
}

impl Images {
    pub(super) fn scan(&mut self, root: &Path) -> Result<()> {
        let root = root.canonicalize()?;
        let mut pending = vec![root];
        while let Some(path) = pending.pop() {
            let meta = path.symlink_metadata()?;
            if meta.is_dir() {
                for child in fs::read_dir(path)? {
                    pending.push(child?.path());
                }
                continue;
            }
            if !meta.is_file() || meta.len() < 16 {
                continue;
            }
            let mut header = [0; 16];
            let mut file = File::open(&path)?;
            file.read_exact(&mut header)?;
            if !matches!(
                FileKind::parse(&header[..]),
                Ok(FileKind::Elf32
                    | FileKind::Elf64
                    | FileKind::MachO32
                    | FileKind::MachO64
                    | FileKind::MachOFat32
                    | FileKind::MachOFat64)
            ) {
                continue;
            }
            let mut bytes = header.to_vec();
            file.read_to_end(&mut bytes)?;
            for slice in slices(&bytes).with_context(|| format!("reading {}", path.display()))? {
                let obj = object::File::parse(slice)
                    .with_context(|| format!("reading {}", path.display()))?;
                if let Some(id) = key(&obj)?
                    && obj.section_by_name(".debug_line").is_some()
                {
                    self.paths.entry(id).or_default().insert(path.clone());
                }
            }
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
        if !self.loaded.contains_key(id) {
            let paths = self
                .paths
                .get(id)
                .with_context(|| format!("no matching symbols for {id}"))?;
            ensure!(paths.len() == 1, "ambiguous symbols for {id}: {paths:?}");
            let path = paths.first().unwrap();
            let lines = load(path, id).with_context(|| format!("loading {}", path.display()))?;
            eprintln!("whit: {id} -> {}", path.display());
            self.loaded.insert(id.to_owned(), lines);
        }
        Ok(&self.loaded[id])
    }

    pub(super) fn resolve(&mut self, id: &str, pc: u64) -> Result<String> {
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
        ensure!(!lines.is_empty(), "no source for {id} at {pc:#x}");
        Ok(lines.join(" <- "))
    }
}
