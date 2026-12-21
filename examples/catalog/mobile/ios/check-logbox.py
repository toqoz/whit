"""Recover a caught Rust panic from the simulator's public OSLog markers."""
import json
from pathlib import Path
import re
from runpy import run_path
import subprocess
import sys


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


def check(products, *, release):
    app = products / "Catalog.app"
    dsym = products / "Catalog.app.dSYM"
    uuid = xcrun("dwarfdump", "--uuid", app / "Catalog").split()[1]
    assert uuid in xcrun("dwarfdump", "--uuid", dsym)
    device = iphone()
    bundle = "dev.whit.catalog"
    xcrun("simctl", "bootstatus", device, "-b")
    xcrun("simctl", "install", device, app)
    args = [] if release else ["-whit-logbox-demo"]
    xcrun("simctl", "launch", "--terminate-running-process", device, bundle, *args)

    def read_log():
        predicate = f'subsystem == "{bundle}" AND category == "whit"'
        return xcrun("simctl", "spawn", device, "log", "show", "--last", "2m",
                     "--style", "compact", "--predicate", predicate)

    image = "macho " + uuid.replace("-", "").lower() + " aarch64"
    check_panic = run_path(str(Path(__file__).resolve().parents[1] / "check_panic.py"))["check_panic"]
    check_panic(read_log, dsym, image, release=release)


if __name__ == "__main__":
    check(Path(sys.argv[1]), release="--release" in sys.argv[2:])
