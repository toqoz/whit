"""Recover a caught Rust panic and measure what survives Swift try! termination."""
import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import re
from runpy import run_path
import struct
import subprocess
from uuid import uuid4


BUNDLE = "dev.whit.catalog"
panic = run_path(str(Path(__file__).resolve().parents[1] / "check_panic.py"))


def xcrun(*args, env=None):
    return subprocess.check_output(["xcrun", *args], env=env, text=True, timeout=180)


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


def terminal(directory, token, output):
    # Only one launch is in flight. Consuming its private file keeps stderr
    # independent of console forwarding, even for an immediate crash.
    paths = list(directory.glob(f"{token}-*.stderr"))
    if len(paths) != 1:
        raise RuntimeError(f"Expected one fatal stderr file, got {len(paths)}")
    path, = paths
    try:
        diagnostic = path.read_text(errors="replace")
    finally:
        path.unlink(missing_ok=True)
    probe = re.search(r"Catalog fatal probe pid=(\d+)", diagnostic)
    if not probe or "try!" not in diagnostic:
        raise RuntimeError(f"Missing Rust probe or Swift try! termination in {path.name}")
    launched = re.findall(rf"{re.escape(BUNDLE)}: (\d+)", output)
    if path.name != f"{token}-{probe[1]}.stderr" or (launched and launched != [probe[1]]):
        raise RuntimeError("Simulator launch and fatal probe PIDs disagree")
    pid = int(probe[1])
    stamps = re.findall(rf"WHIT_NS pid={pid} .*?lines=\[.*?\](?=\r?$)", diagnostic, re.MULTILINE)
    if len(stamps) != 1:
        raise RuntimeError(f"Expected one wait measurement for pid={pid}")
    print(stamps[0])
    return pid


def crash(device, env, directory, token):
    # Keep --console for the process lifetime, including Swift termination.
    result = subprocess.run(
        ["xcrun", "simctl", "launch", "--terminate-running-process", "--console", device, BUNDLE],
        env={**env, "SIMCTL_CHILD_WHIT_CATALOG_CI_FATAL": "1"},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=30,
    )
    return terminal(directory, token, result.stdout)


def read_meter(directory, token, pid, warm=False):
    path = directory / f"{token}-{pid}"
    try:
        owner, locations, frames, n, setup, *writes = struct.unpack("<134I", path.read_bytes())
    finally:
        path.unlink(missing_ok=True)
    if owner != pid or locations > 1 or frames > 128:
        raise RuntimeError(f"Invalid Catalog sink counters for pid={pid}")
    if n > 129 or locations + frames > n or bool(setup) != warm:
        raise RuntimeError(f"Invalid setup or line counters for pid={pid}")
    print(f"SWIFT_NS pid={pid} setup={setup} writes={writes[:n]}")
    return locations, frames


def read_logs(device):
    predicate = f'subsystem == "{BUNDLE}" AND category == "whit"'
    rows = xcrun("simctl", "spawn", device, "log", "show", "--last", "10m",
                 "--style", "json", "--predicate", predicate)
    logs = defaultdict(list)
    for row in json.loads(rows):
        logs[int(row["processID"])].append(row["eventMessage"])
    return {pid: "\n".join(messages) for pid, messages in logs.items()}


def measure(meters, logs, symbols, image):
    message, header, marker, origin = panic["patterns"](image, release=True)
    locations = stacks = recovered = empty = 0
    usable = 0
    sink_locations = sink_stacks = sink_frames = logged_frames = 0
    for pid, (completed, count) in meters.items():
        log = logs.get(pid, "")
        if message in log:
            raise RuntimeError("Release logged the panic payload")
        location = bool(header.search(log))
        frames = marker.findall(log)
        decoded = panic["symbolize"](symbols, frames) if frames else None
        site = bool(decoded and origin.search(decoded.stdout))
        usable += bool(completed and count and location and site)
        sink_locations += completed
        sink_stacks += bool(count)
        sink_frames += count
        logged_frames += len(frames)
        locations += location
        stacks += bool(frames)
        recovered += site
        empty += not location and not frames
        print(f"Swift try! pid={pid} sink_location={bool(completed)} sink_component_frames={count} "
              f"oslog_location={location} oslog_component_frames={len(frames)} "
              f"panic_site_recovered={site}")
    summary = (f"Catalog iOS Release, {len(meters)} Swift `try!` exits.\n\n"
               "| Observation | Exits with location | Exits with component frames | Total component frames |\n"
               "| --- | ---: | ---: | ---: |\n"
               f"| Sink returned | {sink_locations} | {sink_stacks} | {sink_frames} |\n"
               f"| OSLog after exit | {locations} | {stacks} | {logged_frames} |\n\n"
               f"Both checks passed in {usable}/{len(meters)} exits. "
               f"Decoded the panic site from frames in {recovered}/{len(meters)} exits. "
               f"OSLog had neither location nor component frames in {empty}/{len(meters)} exits.")
    print(summary)
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as output:
            print(summary, file=output)
    return usable


def check_delivery(usable, trials):
    # Require 60% (12 of 20 in CI) to catch the original race despite scheduling jitter.
    if usable * 5 < trials * 3:
        raise RuntimeError(f"Only {usable}/{trials} exits met both the sink and OSLog checks")


def check(products, *, release, trials):
    app = products / "Catalog.app"
    dsym = products / "Catalog.app.dSYM"
    uuid = xcrun("dwarfdump", "--uuid", app / "Catalog").split()[1]
    assert uuid in xcrun("dwarfdump", "--uuid", dsym)
    device = iphone()
    xcrun("simctl", "bootstatus", device, "-b")
    xcrun("simctl", "install", device, app)
    meters = {}
    arms = {False: {}, True: {}}
    env = os.environ.copy()
    if trials:
        directory = Path(xcrun("simctl", "get_app_container", device, BUNDLE, "data").strip()) / "tmp"
        directory.mkdir(exist_ok=True)
        token = str(uuid4())
        env["SIMCTL_CHILD_WHIT_CATALOG_CI_METER"] = token
        for pair in range(trials):
            # Counterbalance launch order on one runner with one binary.
            for warm in ((False, True) if pair % 2 == 0 else (True, False)):
                run = {**env, "SIMCTL_CHILD_WHIT_WARM": str(int(warm))}
                pid = crash(device, run, directory, token)
                if pid in meters:
                    raise RuntimeError("Duplicate Catalog process ID during measurement")
                print(f"PAIR pair={pair} warm={int(warm)} pid={pid}")
                meters[pid] = arms[warm][pid] = read_meter(directory, token, pid, warm)
    # Run the caught control last. Require a successful round trip through
    # the same log query before counting any missing reports as data.
    args = [] if release else ["-whit-logbox-demo"]
    launch = xcrun("simctl", "launch", "--terminate-running-process", device, BUNDLE, *args, env=env)
    control = int(re.search(rf"{re.escape(BUNDLE)}: (\d+)", launch)[1])
    if control in meters:
        raise RuntimeError("Duplicate Catalog process ID during measurement")
    logs = {}

    def read_log():
        nonlocal logs
        logs = read_logs(device)
        return logs.get(control, "")

    image = "macho " + uuid.replace("-", "").lower() + " aarch64"
    panic["check_panic"](read_log, dsym, image, release=release)
    if meters:
        locations, frames = read_meter(directory, token, control)
        if locations != 1 or frames == 0:
            raise RuntimeError("Caught panic did not reach the sink counters")
        print(f"Caught control pid={control} sink_location=True sink_component_frames={frames}")
        for warm, group in arms.items():
            print(f"Warmup enabled={warm}")
            check_delivery(measure(group, logs, dsym, image), trials)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("products", type=Path)
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--fatal-trials", type=int, default=0)
    args = parser.parse_args()
    if args.fatal_trials < 0 or (args.fatal_trials and not args.release):
        parser.error("--fatal-trials requires a Release fixture and a nonnegative count")
    check(args.products, release=args.release, trials=args.fatal_trials)
