"""Exercise the Debug LogBox and recover a Release panic on the emulator."""
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from runpy import run_path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent
LIB = "libwhit_catalog.so"
ARCH = {"arm64-v8a": "aarch64", "x86_64": "x86_64"}

# Reuse the accessibility and ADB helpers without running the restoration demo.
helpers = run_path(str(ROOT / "check-restore.py"))
shell, tap, button, wait_for = (helpers[key] for key in ("shell", "tap", "button", "wait_for"))


def build_id(lib, *, stripped):
    elf = subprocess.check_output(["readelf", "-nSW", lib], text=True)
    identity = re.search(r"Build ID: ([0-9a-f]+)", elf)
    assert identity, f"Missing Build ID in {lib}"
    for section in (".debug_line", ".symtab"):
        assert (f" {section} " in elf) != stripped, f"Unexpected {section} state in {lib}"
    return identity[1]


def check_apks(directory):
    # Inspect the final APKs. The app's packaging step can strip a project
    # dependency even when its generated jniLibs still have debug info.
    debug, release = {}, {}
    for variant in ("debug", "release"):
        apk, = (ROOT / "build/outputs/apk" / variant).glob("*.apk")
        with ZipFile(apk) as archive:
            for abi in ARCH:
                lib = directory / f"{variant}-{abi}.so"
                with archive.open(f"lib/{abi}/{LIB}") as src, lib.open("wb") as dest:
                    shutil.copyfileobj(src, dest)
                identity = build_id(lib, stripped=variant == "release")
                if variant == "debug":
                    debug[abi] = lib, identity
                else:
                    symbols = ROOT / "core/build/generated/whit/release/symbols" / abi / LIB
                    assert identity == build_id(symbols, stripped=False), f"Stale symbols for {abi}"
                    release[abi] = symbols, identity
    return debug, release


def check_backtrace(lib, identity, arch):
    # Logcat receives the original marker, even when the UI hides it. Match
    # the loaded image by ID, independent of its path or offset in the APK.
    pid = shell("pidof", "dev.whit.catalog")
    demo = re.compile(
        rf"^rust.backtrace \d+: \[whit:v2 component elf {identity} {arch} (0x[0-9a-f]+)\] "
        r".*demo_catalog_panic.*$", re.MULTILINE)
    deadline = time.monotonic() + 30
    while True:
        log = shell("logcat", "-d", "-v", "raw", f"--pid={pid}", "-s", "Whit:E")
        frame = demo.search(log)
        if frame:
            break
        if time.monotonic() >= deadline:
            raise RuntimeError(f"No named demo frame for {identity} {arch}: {log}")
        time.sleep(0.4)
    # Some profiles only have line tables from the standard library. If the
    # demo has one, check the on-device line against that exact PC in the APK.
    decoded = subprocess.check_output(["addr2line", "-e", lib, "-fi", frame[1]], text=True)
    assert "demo_catalog_panic" in decoded, (decoded, frame[0])
    source = re.search(r"diagnostics\.rs:\d+", decoded)
    if source:
        assert source[0] in frame[0], (decoded, frame[0])
    print(frame[0])
    return source is not None


def check_ui(debug):
    abi = shell("getprop", "ro.product.cpu.abi")
    shell("am", "start", "-W", "-S", "-n", "dev.whit.catalog/.MainActivity", "--ez", "logbox", "true")
    tap(wait_for("panic banner", lambda n: "Catalog LogBox demo" in n.get("text", "")))
    wait_for("panic origin", lambda n: "diagnostics.rs:" in n.get("text", ""))
    has_location = check_backtrace(*debug[abi], ARCH[abi])
    tap(wait_for("backtrace", lambda n: "Rust backtrace (" in n.get("text", "")))
    if has_location:
        wait_for("panic frame", lambda n: "demo_catalog_panic" in n.get("text", ""))
        tap(wait_for("earlier frames", lambda n: "Show earlier frames (" in n.get("text", "")))
        wait_for("expanded stack", lambda n: n.get("text", "").startswith("0: "))
    else:
        wait_for("named Rust frame", lambda n: re.match(r"^\d+: [\w<].*::", n.get("text", "")))
    tap(button("Clear all"))
    button("Sync +10")
    assert "dumped" in shell("uiautomator", "dump", "/sdcard/whit-catalog.xml")
    assert "Catalog LogBox demo" not in shell("cat", "/sdcard/whit-catalog.xml")
    print("Caught a Rust panic, inspected its stack, cleared LogBox and continued using Catalog")


def check_release(release, apk):
    abi = shell("getprop", "ro.product.cpu.abi")
    symbols, identity = release[abi]
    subprocess.run(["adb", "uninstall", "dev.whit.catalog"], check=True, timeout=45)
    subprocess.run(["adb", "install", apk], check=True, timeout=90)
    shell("am", "start", "-W", "-n", "dev.whit.catalog/.MainActivity")
    button("Sync +10")
    pid = shell("pidof", "dev.whit.catalog")

    def read_log():
        return shell("logcat", "-d", "-v", "raw", f"--pid={pid}")

    check_panic = run_path(str(ROOT.parent / "check_panic.py"))["check_panic"]
    check_panic(read_log, symbols, f"elf {identity} {ARCH[abi]}", release=True)


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        debug, release = check_apks(Path(folder))
        check_ui(debug)
        if len(sys.argv) > 1:
            check_release(release, sys.argv[1])
