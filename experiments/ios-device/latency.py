"""Summarize browser/guest traces. Usage: python3 latency.py DIR [DIR ...]."""
import csv
import json
import math
import sys
from bisect import bisect_right
from collections import defaultdict
from itertools import zip_longest
from pathlib import Path


def stats(values):
    ordered = sorted(values)
    if not ordered:
        return {"n": 0}
    if not all(map(math.isfinite, ordered)):
        raise ValueError("Non-finite sample")
    n = len(ordered)
    return {"n": n, "p50": round(ordered[math.ceil(n * .50) - 1], 3),
            "p95": round(ordered[math.ceil(n * .95) - 1], 3), "max": round(ordered[-1], 3)}


def intervals(times):
    return stats(b - a for a, b in zip(times, times[1:]))


def contacts(root):
    with (root / "guest.csv").open() as guest, (root / "touches.csv").open() as trace:
        rows = []
        for g, t in zip_longest(csv.reader(guest), csv.reader(trace)):
            if not g or not t or g[0] != t[0] or math.dist(list(map(float, g[2:])), list(map(float, t[2:]))) > .001:
                raise ValueError("Guest trace and UIKit log disagree")
            rows.append((g[0], float(g[1]), float(g[2]), float(g[3])))
        return rows


def distance(event, pixel):
    return math.hypot(event["x"] - pixel["x"], event["y"] - pixel["y"])


def paced(inputs, pixels, guest):
    # There is one outstanding move. Require both the HID watermark and the
    # observed green marker to agree, independent of what the test reported.
    moves = [(i, e) for i, e in enumerate(inputs)
             if e["phase"] == 1 and e["mode"].startswith("paced-")]
    stages = defaultdict(list)
    invalid_guest = invalid_host = 0
    for i, e in moves:
        f = next((f for f in pixels if f["mode"] == e["mode"] and f["color"] == 1
                  and f["id"] == e["id"] and f["drawn"] >= e["at"] and distance(e, f) < .012), None)
        if f is None:
            continue
        total = f["drawn"] - e["at"]
        stages["canvasMs"].append(total)
        if e.get("seq") == f["seq"] and e.get("nextMs") is not None:
            stages["nextMs"].append(e["nextMs"])
        ingress, hid, sample, encoded, sent = (f[k] for k in ("ingress", "hid", "sampled", "encoded", "sent"))
        if not (0 < ingress <= hid <= sample <= encoded <= sent):
            invalid_host += 1
            continue
        stages["bridgeToHidMs"].append(hid - ingress)
        stages["hidToSurfaceMs"].append(sample - hid)
        stages["captureEncodeMs"].append(encoded - sample)
        stages["encodedToSendMs"].append(sent - encoded)
        # Keep input and return transport combined. Browser and host timestamps
        # never share an epoch. Negative residuals expose inconsistent timestamps.
        stages["transportResidualMs"].append((f["received"] - e["at"]) - (sent - ingress))
        stages["receiveToDecodeMs"].append(f["decoded"] - f["received"])
        stages["decodeToCanvasMs"].append(f["drawn"] - f["decoded"])
        phase, received, x, y = guest[i] if i < len(guest) else ("", 0, 0, 0)
        if phase == "M" and math.hypot(e["x"] - x, e["y"] - y) < .01 and hid <= received <= sample:
            stages["hidToGuestMs"].append(received - hid)
            stages["guestToSurfaceMs"].append(sample - received)
        else:
            invalid_guest += 1
    return {"moves": len(moves), "matched": len(stages["canvasMs"]),
            "invalidHost": invalid_host, "invalidGuest": invalid_guest,
            "negativeResiduals": sum(x < 0 for x in stages["transportResidualMs"]),
            **{name: stats(values) for name, values in stages.items()}}


def continuous(inputs, pixels):
    # A newer input can be in flight while the previous frame is displayed.
    # Match each visible move once, in order, to the nearest commanded point.
    moves = [e for e in inputs if e["mode"] == "continuous" and e["phase"] == 1]
    times = [e["at"] for e in moves]
    lift = next(e["at"] for e in inputs if e["mode"] == "continuous" and e["phase"] == 2)
    drawn, latency, backlog = [], [], []
    cursor = 0
    for f in pixels:
        if f["mode"] != "continuous" or f["color"] != 1:
            continue
        end = bisect_right(times, f["drawn"])
        eligible = (i for i in range(cursor, end) if moves[i]["id"] <= f["id"])
        best = min(eligible, key=lambda i: distance(moves[i], f), default=None)
        if best is None or distance(moves[best], f) >= .012:
            continue
        cursor = best + 1
        drawn.append(f["drawn"])
        latency.append(f["drawn"] - times[best])
        backlog.append(end - cursor)
    return {"moves": len(moves), "matched": len(drawn), "beforeLift": sum(d < lift for d in drawn),
            "matchedPct": round(100 * len(drawn) / len(moves), 2) if moves else 0,
            "inputGapMs": intervals(times), "visibleGapMs": intervals(drawn),
            "canvasMs": stats(latency), "newerMovesAtDraw": stats(backlog)}


def summarize(root):
    trace = json.loads((root / "browser.json").read_text())
    inputs, pixels = trace["inputs"], trace["pixels"]
    summary = {"paced": paced(inputs, pixels, contacts(root)),
               "continuous": continuous(inputs, pixels)}
    (root / "summary.json").write_text(json.dumps(summary, indent=2, allow_nan=False) + "\n")
    for name, data in summary.items():
        print(root.name, name, json.dumps(data, allow_nan=False))


if __name__ == "__main__":
    if not sys.argv[1:]:
        sys.exit(__doc__)
    for directory in sys.argv[1:]:
        summarize(Path(directory))
