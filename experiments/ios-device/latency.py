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


def check_order(inputs, pixels):
    times = [e["at"] for e in inputs]
    if any(type(e.get("id")) is not int or e["id"] != i for i, e in enumerate(inputs, 1)):
        raise ValueError("Missing or out-of-order input id")
    if not all(map(math.isfinite, times)) or times != sorted(times):
        raise ValueError("Invalid input timestamp")
    seq = watermark = drawn = 0
    for f in pixels:
        if not (f["seq"] > seq and drawn <= f["received"] <= f["decoded"] <= f["drawn"]):
            raise ValueError("Out-of-order browser frame or timestamps")
        # HID watermarks can jump or repeat, but never refer to a future input.
        if type(f.get("id")) is not int or not watermark <= f["id"] <= bisect_right(times, f["received"]):
            raise ValueError(f"Invalid HID watermark on frame {f['seq']}")
        seq, watermark, drawn = f["seq"], f["id"], f["drawn"]


def paced(inputs, pixels, guest):
    # There is one outstanding move. Require both the HID watermark and the
    # observed green marker to agree, independent of what the test reported.
    moves = [(i, e) for i, e in enumerate(inputs)
             if e["phase"] == 1 and e["mode"].startswith("paced-")]
    stages = defaultdict(list)
    invalid_guest = invalid_host = 0
    for i, e in moves:
        f = next((f for f in pixels if f["mode"] == e["mode"] and f["color"] == 1
                  and f["id"] == e["id"] and f["received"] >= e["at"] and distance(e, f) < .012), None)
        if f is None:
            continue
        total = f["drawn"] - e["at"]
        stages["canvasMs"].append(total)
        if "checked" in f:
            stages["observerMs"].append(f["checked"] - f["drawn"])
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
        # HTTP headers and complete WebSocket messages reach JS at different
        # points. Include decode for a comparable end boundary.
        stages["transportAndDecodeMs"].append((f["decoded"] - e["at"]) - (sent - ingress))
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


def continuous(inputs, pixels, mode="continuous"):
    # A newer input can be in flight while the previous frame is displayed.
    # Match each visible move once, in order, to the nearest commanded point.
    requested = 60 if mode == "burst" else 30
    # Keep the acceptance radius smaller than half the waypoint spacing.
    tolerance = min(.012, math.hypot(.7, .47) * .49 / requested)
    moves = [e for e in inputs if e["mode"] == mode and e["phase"] == 1]
    times = [e["at"] for e in moves]
    lifts = [e["at"] for e in inputs if e["mode"] == mode and e["phase"] == 2]
    if len(lifts) != 1:
        raise ValueError(f"Expected one {mode} release")
    lift = lifts[0]
    # Only the last canvas write before each rAF survives overwrites.
    # This is still not a measurement of physical display presentation.
    last = {f["raf"]: f["seq"] for f in pixels if "raf" in f}
    drawn, latency, backlog, observer = [], [], [], []
    first = second = False
    cursor = survived = 0
    for f in pixels:
        if f["mode"] != mode or f["color"] != 1:
            continue
        end = bisect_right(times, f["received"])
        eligible = (i for i in range(cursor, end) if moves[i]["id"] <= f["id"])
        best = min(eligible, key=lambda i: distance(moves[i], f), default=None)
        if best is None or distance(moves[best], f) >= tolerance:
            continue
        if f["drawn"] < lift:
            t = (f["x"] - .15) / .7
            first |= .08 < t < .48
            second |= first and .52 < t < .92
        cursor = best + 1
        drawn.append(f["drawn"])
        latency.append(f["drawn"] - times[best])
        backlog.append(bisect_right(times, f["drawn"]) - cursor)
        survived += last.get(f.get("raf")) == f["seq"]
        if "checked" in f:
            observer.append(f["checked"] - f["drawn"])
    before = sum(d < lift for d in drawn)
    return {"requested": requested, "moves": len(moves), "matched": len(drawn),
            "lastAtRaf": survived if last else None, "observerMs": stats(observer),
            "beforeLift": before, "afterLift": len(drawn) - before, "crossedBothHalves": second,
            "beforeLiftPct": round(100 * before / requested, 2),
            "matchedPct": round(100 * len(drawn) / requested, 2),
            "matchedOfDeliveredPct": round(100 * len(drawn) / len(moves), 2) if moves else 0,
            "inputGapMs": intervals(times), "visibleGapMs": intervals(drawn),
            "canvasMs": stats(latency), "newerMovesAtDraw": stats(backlog)}


def verify(summary):
    paced = summary["paced"]
    if not (paced["matched"] == paced["moves"] == 32 and paced["invalidHost"] == 0):
        raise ValueError("Expected 32 paced moves with matching pixels, ids and ordered host timestamps")
    if not summary["continuous"]["crossedBothHalves"]:
        raise ValueError("Missing matched movement in one or both halves before lift")


def summarize(root):
    trace = json.loads((root / "browser.json").read_text())
    inputs, pixels = trace["inputs"], trace["pixels"]
    check_order(inputs, pixels)
    summary = {"paced": paced(inputs, pixels, contacts(root)),
               "continuous": continuous(inputs, pixels)}
    if any(e["mode"] == "burst" for e in inputs):
        summary["burst"] = continuous(inputs, pixels, "burst")
        summary["burst"]["driverGapMs"] = intervals(trace.get("driverMs", []))
    (root / "summary.json").write_text(json.dumps(summary, indent=2, allow_nan=False) + "\n")
    for name, data in summary.items():
        print(root.name, name, json.dumps(data, allow_nan=False))
    verify(summary)


if __name__ == "__main__":
    if not sys.argv[1:]:
        sys.exit(__doc__)
    for directory in sys.argv[1:]:
        summarize(Path(directory))
