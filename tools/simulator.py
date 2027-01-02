"""Print the identifier of the simulator for a check.

With a name, use the simulator of that name and create it if there is none, so
that later checks find it again. Without one, use the newest installed one.
"""
import argparse
import json
import re
import subprocess

# What to create for a name.
KINDS = {"iPhone": "iPhone 17", "iPad": "iPad (A16)"}


def simctl(*args):
    return subprocess.check_output(["xcrun", "simctl", *args], text=True)


def version(text):
    return tuple(map(int, re.split("[.-]", text)))


def find(family, minimum, name):
    choices = []
    for runtime, devices in json.loads(simctl("list", "devices", "available", "--json"))["devices"].items():
        match = re.search(r"\.iOS-([0-9-]+)$", runtime)
        if not match or version(match[1]) < minimum:
            continue
        for device in devices:
            if device["name"] == name if name else device["name"].startswith(family):
                choices.append((version(match[1]), device["state"] == "Booted", device["udid"]))
    return max(choices)[2] if choices else None


def create(family, minimum, name):
    runtimes = [runtime for runtime in json.loads(simctl("list", "runtimes", "available", "--json"))["runtimes"]
                if runtime["platform"] == "iOS" and version(runtime["version"]) >= minimum]
    if not runtimes:
        return None
    newest = max(runtimes, key=lambda runtime: version(runtime["version"]))
    return simctl("create", name, KINDS[family], newest["identifier"]).strip()


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("family", choices=KINDS)
parser.add_argument("minimum", type=version, help="the oldest iOS version to use")
parser.add_argument("name", nargs="?")
args = parser.parse_args()
device = find(args.family, args.minimum, args.name)
if not device and args.name:
    device = create(args.family, args.minimum, args.name)
if not device:
    parser.exit(1, f"Install an {args.family} simulator with iOS {'.'.join(map(str, args.minimum))} or newer\n")
print(device)
