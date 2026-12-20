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

    def capture(mode):
        return subprocess.check_output([sys.executable, "-c", CLIENT, shipped, mode],
                                       text=True, timeout=30)

    log = capture("on")
    assert "rust.panic " in log and "message=archive test" in log, log
    assert capture("off").splitlines() == log.splitlines()[:1], log

    # Independently locate the private function so system frames need no symbols.
    notes = subprocess.check_output(["readelf", "-n", shipped], text=True)
    build_id = re.search(r"Build ID: ([0-9a-f]+)", notes)[1]
    names = subprocess.check_output(["nm", "-S", "--defined-only", library], text=True)
    symbol = next(line for line in names.splitlines() if "private_panic_site" in line)
    start, size = (int(field, 16) for field in symbol.split()[:2])
    pattern = rf"rust\.backtrace \d+: \[whit:v1 elf {build_id} \w+ (0x[0-9a-f]+)\]"
    frames = [line for line in log.splitlines() if (match := re.match(pattern, line))
              and start <= int(match[1], 16) < start + size]
    assert len(frames) == 1 and "<unknown>" in frames[0], log

    # Move the exact archive to another working directory. Replace the original
    # with a different build of the same project under the same library name.
    analysis = directory / "analysis"
    symbols = analysis / "symbols"
    symbols.mkdir(parents=True)
    archive = symbols / "renamed.so"
    shutil.copyfile(library, archive)
    stale = build(directory, SOURCE.replace("archive test", "another build"))
    whit = Path(os.environ["CARGO_TARGET_DIR"]) / "debug/whit"

    def symbolize(*args):
        return subprocess.run([whit, "symbolize", *args], cwd=analysis, timeout=30,
                              input=f"E Whit: {frames[0]}\n", text=True, capture_output=True,
                              env=dict(os.environ, HOME=str(analysis), CARGO_TARGET_DIR=str(analysis / "target")))

    result = symbolize()
    assert result.returncode != 0 and "--symbols" in result.stderr and "--auto" in result.stderr, result
    line = SOURCE[:SOURCE.index("panic!(")].count("\n") + 1
    for result in (symbolize("--symbols", symbols), symbolize("--auto")):
        assert result.returncode == 0, result
        assert "private_panic_site" in result.stdout and f"src/lib.rs:{line}" in result.stdout, result

    # Explicit sources must never fall back to matching files in the current directory.
    explicit = symbolize("--symbols", stale.parent)
    shutil.copyfile(stale, archive)
    for result in (explicit, symbolize("--auto")):
        assert result.returncode != 0 and build_id in result.stderr, result
        assert "unresolved" in result.stdout and "private_panic_site" not in result.stdout, result
    print("Restored a stripped release frame and rejected a stale archive")


if __name__ == "__main__":
    if sys.platform != "linux":
        sys.exit("Run this check on Linux with binutils")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    os.environ.update(CARGO_TARGET_DIR=str(target), LC_ALL="C", RUST_BACKTRACE="0", RUST_LIB_BACKTRACE="0")
    with tempfile.TemporaryDirectory(prefix="whit symbols ") as tmp:
        check(Path(tmp))
