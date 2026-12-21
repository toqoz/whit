"""Linux regression for a stripped release library and an offline symbol archive."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = """use std::{panic, sync::mpsc};
use whit_tracing::native::{PanicOptions, PanicReporter};

#[inline(never)]
fn private_panic_site() {
    panic!("archive test");
}

#[unsafe(no_mangle)]
pub extern "C" fn report(disable_stack: bool) {
    let mut options = PanicOptions::default();
    if disable_stack { options.backtrace = false; }
    let (tx, rx) = mpsc::channel();
    let reporter = PanicReporter::start(options, move |line| tx.send(line).is_ok()).unwrap();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| reporter.report(info)));
    let _ = panic::catch_unwind(private_panic_site);
    panic::set_hook(previous);
    for line in rx { println!("{line}"); }
}
"""
CLIENT = """import ctypes, sys
lib = ctypes.CDLL(sys.argv[1])
lib.report.argtypes = [ctypes.c_bool]
lib.report.restype = None
lib.report(sys.argv[2] == "off")
"""


def build(directory, source):
    (directory / "src/lib.rs").write_text(source)
    out = directory / "build"
    subprocess.run([
        "cargo", "run", "--quiet", "--locked", "-p", "whit-build", "--",
        "build", "host", "--release", "--no-bindings",
        "--manifest-path", directory / "Cargo.toml", "--out-dir", out,
    ], cwd=ROOT, check=True)
    return out / "symbols/host/libprobe.so"


def check(directory):
    (directory / "src").mkdir()
    (directory / "Cargo.toml").write_text(f"""
[workspace]
[package]
name = "probe"
version = "0.1.0"
edition = "2024"
[lib]
crate-type = ["cdylib"]
[dependencies]
whit-tracing = {{ path = "{ROOT / 'tracing'}" }}
""")
    library = build(directory, SOURCE)
    shipped = directory / "libprobe.so"
    subprocess.run(["strip", "--strip-unneeded", "-o", shipped, directory / "build/lib/libprobe.so"],
                   check=True)

    def capture(mode, path=shipped):
        return subprocess.check_output([sys.executable, "-c", CLIENT, path, mode],
                                       text=True, timeout=30)

    log = capture("on")
    assert "rust.panic " in log and "message=archive test" in log, log
    assert capture("off").splitlines() == log.splitlines()[:1], log

    # Cross-check the runtime's component tag and PC against the shipped ELF
    # and the unstripped symbol table. Release markers must end at the bracket.
    notes = subprocess.check_output(["readelf", "-n", shipped], text=True)
    build_id = re.search(r"Build ID: ([0-9a-f]+)", notes)[1]
    names = subprocess.check_output(["nm", "-S", "--defined-only", library], text=True)
    symbol = next(line for line in names.splitlines() if "private_panic_site" in line)
    start, size = (int(field, 16) for field in symbol.split()[:2])
    pattern = r"rust\.backtrace \d+: \[whit:v2 (component|external) elf ([0-9a-f]+) \w+ (0x[0-9a-f]+)\]"
    frames, external = [], []
    for line in log.splitlines():
        if "[whit:" not in line or line.endswith("[whit:v2 external <unavailable>]"):
            continue
        match = re.fullmatch(pattern, line)
        assert match and (match[1] == "component") == (match[2] == build_id), line
        if match[1] == "external":
            external.append(line)
        elif start <= int(match[3], 16) < start + size:
            frames.append(line)
    assert len(frames) == 1 and external, log
    frame = f"E Whit: {frames[0]}\n"
    outside = external[0] + "\n"

    # Move the exact archive to another working directory. Replace the original
    # with a different build of the same project under the same library name.
    analysis = directory / "analysis"
    symbols = analysis / "symbols"
    symbols.mkdir(parents=True)
    archive = symbols / "renamed.so"
    shutil.copyfile(library, archive)
    stale = build(directory, SOURCE.replace("archive test", "another build"))
    other = next(line for line in capture("on", stale).splitlines() if "[whit:v2 component " in line)
    assert re.fullmatch(pattern, other) and build_id not in other, other
    whit = Path(os.environ["CARGO_TARGET_DIR"]) / "debug/whit"

    def symbolize(*args, text=frame, ok=True):
        result = subprocess.run([whit, "symbolize", *args], cwd=analysis, timeout=30,
                                input=text, text=True, capture_output=True,
                                env=dict(os.environ, HOME=str(analysis), CARGO_TARGET_DIR=str(analysis / "target")))
        assert (result.returncode == 0) == ok, result
        return result

    result = symbolize(ok=False)
    assert "--symbols" in result.stderr and "--auto" in result.stderr, result
    line = SOURCE[:SOURCE.index("panic!(")].count("\n") + 1
    debug = frame.rstrip() + " <unknown>\r\n"
    for result in (symbolize("--symbols", symbols, "--strict"), symbolize("--auto", text=debug)):
        assert "private_panic_site" in result.stdout and f"src/lib.rs:{line}" in result.stdout, result

    # The complete log includes libffi and system frames.
    result = symbolize("--symbols", symbols, text=log)
    assert "private_panic_site" in result.stdout and "unresolved" in result.stdout, result
    assert result.stdout.count(" => ") == log.count("[whit:v2 component "), result
    symbolize("--symbols", symbols, "--strict", text=log, ok=False)
    jit = "rust.backtrace 29: [whit:v2 external <unavailable>]\n"
    assert "external image ID unavailable" in symbolize("--auto", text=frame + jit).stdout
    symbolize("--auto", "--strict", text=frame + jit, ok=False)
    missing = symbolize("--auto", text=frame + jit.replace("external", "component"), ok=False)
    assert "component image ID unavailable" in missing.stderr, missing
    absent = symbolize("--auto", text=frame + "rust.backtrace 0: <unavailable>\n", ok=False)
    assert "no frame address or image ID captured" in absent.stderr, absent
    symbolize("--auto", text=frame.replace("v2 component", "v2 external") + outside, ok=False)
    symbolize("--auto", text=frame + jit.replace("]", "]]"), ok=False)
    mixed = symbolize("--auto", text=frame + other + "\n", ok=False)
    assert "private_panic_site" in mixed.stdout and "unresolved" in mixed.stdout, mixed

    # A linker stub has a valid code address but no DWARF source. Require
    # at least one real hit in each component, including in mixed logs.
    def stub(path, line):
        sections = subprocess.check_output(["readelf", "-SW", path], text=True)
        addr = re.search(r"\] \.plt\s+PROGBITS\s+([0-9a-fA-F]+)", sections)
        assert addr, sections
        return re.sub(r"0x[0-9a-f]+\]", f"0x{addr[1]}]", line)

    gap = stub(archive, frame)
    partial = symbolize("--auto", text=gap + frame)
    assert "unresolved" in partial.stdout and "component 1/2" in partial.stderr, partial
    symbolize("--auto", text=gap, ok=False)
    symbolize("--auto", "--strict", text=frame + gap, ok=False)
    invalid = re.sub(r"0x[0-9a-f]+\]", "0xffffffffffffffff]", frame)
    symbolize("--auto", text=frame + invalid, ok=False)
    symbolize("--symbols", archive, "--symbols", stale, text=frame + stub(stale, other), ok=False)

    # An archived copy and a local build can both appear in automatic search.
    copy = analysis / ".whit/symbols/copy.so"
    copy.parent.mkdir(parents=True)
    shutil.copyfile(archive, copy)
    assert "private_panic_site" in symbolize("--auto", "--strict").stdout

    # Keep the ELF ID but change a symbol, as a post-link edit could do.
    copy.write_bytes(archive.read_bytes().replace(b"private_panic_site", b"altered_panic_site"))
    conflict = symbolize("--auto", ok=False)
    assert "ambiguous" in conflict.stdout + conflict.stderr and " => " not in conflict.stdout, conflict
    copy.unlink()

    broken = symbols / "broken.so"
    broken.write_bytes(archive.read_bytes()[:32])
    result = symbolize("--auto")
    assert broken.name in result.stderr and "private_panic_site" in result.stdout, result
    symbolize("--auto", "--strict", ok=False)
    broken.unlink()

    # Explicit sources must never fall back to matching files in the current directory.
    explicit = symbolize("--symbols", stale.parent, ok=False)
    shutil.copyfile(stale, archive)
    for result in (explicit, symbolize("--auto", ok=False)):
        assert build_id in result.stderr, result
        assert "unresolved" in result.stdout and "private_panic_site" not in result.stdout, result
    print("Restored a stripped release frame and rejected a stale archive")


if __name__ == "__main__":
    if sys.platform != "linux":
        sys.exit("Run this check on Linux with binutils")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    os.environ.update(CARGO_TARGET_DIR=str(target), LC_ALL="C", RUST_BACKTRACE="0", RUST_LIB_BACKTRACE="0")
    with tempfile.TemporaryDirectory(prefix="whit symbols ") as tmp:
        check(Path(tmp))
