"""Summarize input dispatch and UIKit publication: python3 responsiveness.py DIR ..."""
import csv
import json
import math
import sys
from collections import Counter, defaultdict
from pathlib import Path

from latency import check_order, distance, intervals, stats


def match(events, pixels, requested):
    # In an open-loop drag the HID watermark can run ahead of the marker.
    # Match a waypoint at most once. Reject adjacent points even at 60 Hz.
    tolerance = min(.012, .49 * math.hypot(.7, .47) / requested) if requested else .012
    start = 0
    for f in pixels:
        if f["color"] != 1:
            continue
        eligible = (i for i in range(start, len(events))
                    if events[i]["mode"] == f["mode"] and events[i]["at"] <= f["received"]
                    and (events[i]["id"] <= f["id"] if requested else events[i]["id"] == f["id"]))
        index = min(eligible, key=lambda i: distance(events[i], f), default=None)
        if index is not None and distance(events[index], f) < tolerance:
            yield events[index], f
            start = index + 1


def timings(events, pixels, requested=0, lift=None):
    pairs = list(match(events, pixels, requested))
    last = {f["raf"]: f["seq"] for f in pixels if "raf" in f}
    frames = [f for _, f in pairs if last.get(f.get("raf")) == f["seq"]]
    source = [e for e in events if e.get("sourceAt") is not None]
    result = dict(inputs=len(events), matched=len(pairs),
                  kinds=dict(Counter(e.get("kind") or "unknown" for e in events)),
                  dispatchMs=stats(e["at"] - e["sourceAt"] for e in source),
                  canvasMs=stats(f["drawn"] - e["at"] for e, f in pairs),
                  sourceToCanvasMs=stats(f["drawn"] - e["sourceAt"] for e, f in pairs
                                         if e.get("sourceAt") is not None),
                  lastAtRaf=len(frames) if last else None)
    # A callback timestamp shared by several writes is not physical presentation.
    result["canvasToCallbackMs"] = stats(e["nextMs"] - e["canvasMs"] for e, f in pairs
                                         if e.get("seq") == f["seq"] and "nextMs" in e)
    if requested:
        result.update(requested=requested, beforeLift=sum(f["drawn"] < lift["at"] for _, f in pairs),
                      sourceGapMs=intervals([e["sourceAt"] for e in source]),
                      inputGapMs=intervals([e["at"] for e in events]),
                      drawnGapMs=intervals([f["drawn"] for _, f in pairs]),
                      rafGapMs=intervals([f["raf"] for f in frames]))
        if lift.get("sourceAt") is not None:
            result["beforeLiftSource"] = sum(f["drawn"] < lift["sourceAt"] for _, f in pairs)
    return result, pairs


def stages(pairs, guest, draws, downs):
    samples = defaultdict(list)
    for e, f in pairs:
        # Bridge, helper and guest timestamps share Mach time. Browser
        # timestamps have a different origin, so subtract durations only.
        samples["transportResidualMs"].append(f["received"] - e["at"] - (f["sent"] - f["ingress"]))
        # Coalesced moves cannot shift subsequent presses. Paced gestures
        # precede the two open-loop drags and have a one-to-one trace.
        press = e["phase"] == 0
        row = downs.get(e["id"]) if press else guest[e["id"] - 1] if e["id"] <= len(guest) else None
        if row is None:
            continue
        phase, received, x, y = row
        t = float(received)
        if (phase != ("B" if press else "M") or math.hypot(float(x)-e["x"], float(y)-e["y"]) >= .01
                or not f["hid"] <= t <= f["sampled"]):
            continue
        samples["hidToGuestMs"].append(t - f["hid"])
        samples["guestToSampleMs"].append(f["sampled"] - t)
        if (phase, t) not in draws:
            continue
        displayed, published, notified = draws[phase, t]
        if t <= displayed <= published:
            samples["guestToDisplayMs"].append(displayed - t)
            samples["displayToPublishMs"].append(published - displayed)
            samples["publishToSampleMs"].append(f["sampled"] - published)
            if notified:
                # The host can win a race against the post-write timestamp.
                samples["publishToNotifyMs"].append(notified - published)
                samples["notifyToSampleMs"].append(f["sampled"] - notified)
    return {k: stats(values) for k, values in samples.items()}


def report(trace, guest, draws):
    inputs, pixels = trace["inputs"], trace["pixels"]
    check_order(inputs, pixels)
    presses = [e for e in inputs if e["phase"] == 0]
    paced = [e for e in inputs if e["mode"].startswith("paced-") and e["phase"] == 1]
    downs = dict(zip((e["id"] for e in presses), (g for g in guest if g[0] == "B")))
    result = {}
    for name, events in (("firstPress", presses[:1]), ("otherPress", presses[1:]), ("paced", paced)):
        result[name], pairs = timings(events, pixels)
        result[name].update(stages(pairs, guest, draws, downs))
    for mode, requested in (("continuous", 30), ("burst", 60)):
        events = [e for e in inputs if e["mode"] == mode]
        lift = next((e for e in events if e["phase"] == 2), None)
        if lift is not None:
            moves = [e for e in events if e["phase"] == 1]
            result[mode], _ = timings(moves, pixels, requested, lift)
    if "burst" in result:
        result["burst"]["driverGapMs"] = intervals(trace.get("driverMs", []))
    return result


def summarize(root):
    with (root / "guest.csv").open() as stream:
        guest = list(csv.reader(stream))
    draws = {}
    if (root / "draw.csv").exists():
        with (root / "draw.csv").open() as stream:
            for phase, t, displayed, published, notified in csv.reader(line for line in stream if not line.startswith("\0")):
                draws[phase, float(t)] = tuple(map(float, (displayed, published, notified)))
    result = report(json.loads((root / "browser.json").read_text()), guest, draws)
    (root / "responsiveness.json").write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    for name, row in result.items():
        print(root.name, name, row["matched"], "matches, source to canvas ms", row["sourceToCanvasMs"])


if __name__ == "__main__":
    if not sys.argv[1:]:
        sys.exit(__doc__)
    for folder in sys.argv[1:]:
        summarize(Path(folder))
