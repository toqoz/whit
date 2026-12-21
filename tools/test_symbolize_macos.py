"""Resolve both slices of a universal Mach-O with a detached dSYM."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ARCHES = {"arm64": "aarch64", "x86_64": "x86_64"}
SOURCE = """int whit_probe(void) { return 7; }
int main(void) { return whit_probe(); }
"""


def check(directory):
    def xcrun(*args):
        return subprocess.check_output(["xcrun", *args], cwd=directory, text=True)

    for arch in ARCHES:
        # Distinct filenames make selecting the wrong slice observable.
        (directory / f"{arch}.c").write_text(SOURCE)
        target = f"{arch}-apple-macos14.0"
        xcrun("clang", "-target", target, "-g", "-c", f"{arch}.c", "-o", f"{arch}.o")
        xcrun("clang", "-target", target, f"{arch}.o", "-o", arch)
    xcrun("lipo", "-create", *ARCHES, "-output", "Probe")
    xcrun("dsymutil", "Probe", "-o", "Probe.dSYM")

    # Read UUIDs and unslid addresses from the executable, independently of the dSYM.
    uuids = xcrun("dwarfdump", "--uuid", "Probe")
    ids = {arch: uuid.replace("-", "").lower()
           for uuid, arch in re.findall(r"UUID: ([0-9a-fA-F-]+) \((\w+)\)", uuids)}
    assert ids.keys() == ARCHES.keys() and len(set(ids.values())) == 2, uuids
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()

    def symbolize(uuid, arch, pc):
        frame = f"rust.backtrace 0: [whit:v2 component macho {uuid} {arch} 0x{pc}]\n"
        return subprocess.run([target_dir / "debug/whit", "symbolize", "--symbols", "Probe.dSYM"],
                              cwd=directory, input=frame, text=True, capture_output=True, timeout=30)

    for arch, rust_arch in ARCHES.items():
        names = xcrun("nm", "-arch", arch, "Probe")
        probe = re.search(r"^([0-9a-fA-F]+)\s+T\s+_whit_probe$", names, re.MULTILINE)
        assert probe, names
        pc = probe[1]
        result = symbolize(ids[arch], rust_arch, pc)
        assert result.returncode == 0, result
        assert "whit_probe" in result.stdout and f"{arch}.c:1" in result.stdout, result

        other = "x86_64" if arch == "arm64" else "aarch64"
        result = symbolize(ids[arch], other, pc)
        assert result.returncode != 0 and "no matching symbols" in result.stderr, result
        assert "unresolved" in result.stdout and "whit_probe" not in result.stdout, result
    print("Resolved both universal dSYM slices and rejected mismatched architectures")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="whit symbols ") as tmp:
        check(Path(tmp))
