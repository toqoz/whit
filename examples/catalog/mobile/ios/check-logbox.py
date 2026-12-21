"""Recover a caught Rust panic and measure what survives Swift try! termination."""
import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import re
from runpy import run_path
import subprocess


BUNDLE = "dev.whit.catalog"
panic = run_path(str(Path(__file__).resolve().parents[1] / "check_panic.py"))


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


def crash(device):
    # --console waits for exit. Swift's terminal diagnostic confirms that we
    # reached the fatal boundary even if the reporter wrote nothing to OSLog.
    result = subprocess.run(
        ["xcrun", "simctl", "launch", "--terminate-running-process", "--console", device, BUNDLE],
        env={**os.environ, "SIMCTL_CHILD_WHIT_CATALOG_CI_FATAL": "1"},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30,
    )
    probe = re.search(r"Catalog fatal probe pid=(\d+)", result.stdout)
    if not probe or "try!" not in result.stdout:
        raise RuntimeError(f"Missing Swift try! termination (simctl {result.returncode}): "
                           f"{result.stdout[-1500:]}")
    return int(probe[1])


def read_logs(device):
    predicate = f'subsystem == "{BUNDLE}" AND category == "whit"'
    rows = xcrun("simctl", "spawn", device, "log", "show", "--last", "10m",
                 "--style", "json", "--predicate", predicate)
    logs = defaultdict(list)
    for row in json.loads(rows):
        logs[int(row["processID"])].append(row["eventMessage"])
    return {pid: "\n".join(messages) for pid, messages in logs.items()}


def measure(pids, logs, symbols, image):
    message, header, marker, origin = panic["patterns"](image, release=True)
    locations = stacks = recovered = empty = 0
    for pid in pids:
        log = logs.get(pid, "")
        if message in log:
            raise RuntimeError("Release logged the panic payload")
        location = bool(header.search(log))
        frames = marker.findall(log)
        decoded = panic["symbolize"](symbols, frames) if frames else None
        site = bool(decoded and origin.search(decoded.stdout))
        locations += location
        stacks += bool(frames)
        recovered += site
        empty += not location and not frames
        print(f"Swift try! pid={pid} location={location} component_frames={len(frames)} "
              f"panic_site_recovered={site}")
    summary = (f"Catalog iOS Release, {len(pids)} Swift try! exits: "
               f"{locations} locations, {stacks} with component frames, "
               f"{recovered} with panic site decoded from frames, {empty} with neither location nor frames.")
    print(summary)
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as output:
            print(summary, file=output)


def check(products, *, release, trials):
    app = products / "Catalog.app"
    dsym = products / "Catalog.app.dSYM"
    uuid = xcrun("dwarfdump", "--uuid", app / "Catalog").split()[1]
    assert uuid in xcrun("dwarfdump", "--uuid", dsym)
    device = iphone()
    xcrun("simctl", "bootstatus", device, "-b")
    xcrun("simctl", "install", device, app)
    pids = [crash(device) for _ in range(trials)]
    # Run the caught control last. Require a successful round trip through
    # the same log query before counting any missing reports as data.
    args = [] if release else ["-whit-logbox-demo"]
    launch = xcrun("simctl", "launch", "--terminate-running-process", device, BUNDLE, *args)
    control = int(re.search(rf"{re.escape(BUNDLE)}: (\d+)", launch)[1])
    if len(set([control, *pids])) != trials + 1:
        raise RuntimeError("Duplicate Catalog process ID during measurement")
    logs = {}

    def read_log():
        nonlocal logs
        logs = read_logs(device)
        return logs.get(control, "")

    image = "macho " + uuid.replace("-", "").lower() + " aarch64"
    panic["check_panic"](read_log, dsym, image, release=release)
    if pids:
        measure(pids, logs, dsym, image)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("products", type=Path)
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--fatal-trials", type=int, default=0)
    args = parser.parse_args()
    if args.fatal_trials < 0 or (args.fatal_trials and not args.release):
        parser.error("--fatal-trials requires a Release fixture and a nonnegative count")
    check(args.products, release=args.release, trials=args.fatal_trials)
