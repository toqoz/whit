"""Recover a caught Rust panic from the simulator's public OSLog markers."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time


def xcrun(*args):
    return subprocess.check_output(["xcrun", *args], text=True, timeout=180)


def iphone():
    devices = json.loads(xcrun("simctl", "list", "devices", "available", "--json"))["devices"]
    choices = []
    for runtime, models in devices.items():
        match = re.search(r"\.iOS-([0-9-]+)$", runtime)
        if not match:
            continue
        version = tuple(map(int, match[1].split("-")))
        for model in models:
            if version >= (18,) and model["name"].startswith("iPhone"):
                choices.append((version, model["state"] == "Booted", model["udid"]))
    assert choices, "No available iPhone simulator with iOS 18 or later"
    return max(choices)[2]


def check(products):
    app = products / "Catalog.app"
    dsym = products / "Catalog.app.dSYM"
    uuid = xcrun("dwarfdump", "--uuid", app / "Catalog").split()[1]
    assert uuid in xcrun("dwarfdump", "--uuid", dsym)
    marker = re.compile(r"rust\.backtrace \d+: \[whit:v2 component macho "
                        + uuid.replace("-", "").lower() + r" aarch64 0x[0-9a-f]+\]")
    # The hook and demo live in the same source file. Resolving the hook
    # alone does not establish that unwinding reached the original panic.
    source = Path(__file__).resolve().parents[2] / "src/diagnostics.rs"
    site, = (n for n, line in enumerate(source.read_text().splitlines(), 1)
             if 'panic!("Catalog LogBox demo")' in line)
    origin = re.compile(rf" => .*demo_catalog_panic.*diagnostics\.rs:{site}\b")
    whit = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/whit"
    device = iphone()
    bundle = "dev.whit.catalog"
    xcrun("simctl", "bootstatus", device, "-b")
    xcrun("simctl", "install", device, app)
    xcrun("simctl", "launch", device, bundle, "-whit-logbox-demo")
    # Filter by the installed executable's UUID. The simulator profile
    # may show private suffixes. Never pass them to the symbolizer.
    predicate = f'subsystem == "{bundle}" AND category == "whit"'
    deadline = time.monotonic() + 75
    info = ""
    while time.monotonic() < deadline:
        time.sleep(2)
        log = xcrun("simctl", "spawn", device, "log", "show", "--last", "2m",
                    "--style", "compact", "--predicate", predicate)
        frames = marker.findall(log)
        info = f"{len(frames)} matching frames, panic header {'rust.panic' in log}"
        if not frames or "rust.panic" not in log:
            continue
        result = subprocess.run([whit, "symbolize", "--symbols", dsym], text=True,
                                input="\n".join(frames), capture_output=True, timeout=30)
        # Require success for the full component stack, including code with
        # no line information, and strict success for the panic site itself.
        for line in result.stdout.splitlines():
            if origin.search(line):
                if result.returncode:
                    raise RuntimeError(f"Could not decode the full component stack: {result.stderr}")
                for summary in result.stderr.splitlines():
                    if summary.startswith("whit: component "):
                        print(summary)
                subprocess.run([whit, "symbolize", "--strict", "--symbols", dsym],
                               input=marker.search(line)[0], text=True, check=True, timeout=30)
                print(f"Recovered the Catalog panic from simulator OSLog with dSYM {uuid}")
                return
        relevant = [line for line in result.stdout.splitlines()
                    if "diagnostics.rs" in line or "demo_catalog_panic" in line]
        info += f"\n{result.stderr[:1000]}\n{relevant[:5]}"
    raise RuntimeError(f"No symbolicated panic site for {uuid}. {info}")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
