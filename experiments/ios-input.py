"""Pool complete stock Chrome trials from one or more matching comparison runs."""
import json
import math
import sys
from collections import defaultdict
from pathlib import Path


def percentiles(values):
    ordered = sorted(values)
    return " / ".join(f"{ordered[math.ceil(len(ordered) * p) - 1]:.1f}" for p in (.5, .95))


def samples(roots):
    groups = defaultdict(list)
    for root in roots:
        files = sorted(root.rglob("input.json"))
        if not files:
            raise ValueError(f"No input.json in {root}")
        for path in files:
            for trial in json.loads(path.read_text()):
                if trial["config"] != "stock":
                    continue
                events = trial["events"]
                if trial.get("error") or [e["phase"] for e in events] != [0, 1, 1, 2] * 5:
                    raise ValueError(f"Incomplete comparison in {path} round {trial['round']}")
                for i, e in enumerate(events, 1):
                    f = e["frame"]
                    if (f["id"] != i or e["id"] != i or
                            not e["sourceAt"] <= e["at"] + .2 or
                            not e["at"] <= f["drawn"] + .2 or
                            not f["drawn"] <= e["verified"] + .2):
                        raise ValueError(f"Invalid id or timestamp in {path} round {trial['round']}")
                    groups[trial["flags"], e["phase"]].append(e)
    return groups


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    print("| Variant | Phase | n | Dispatch | Handler to canvas | Event to canvas | Event to DOM check |")
    print("| --- | --- | ---: | ---: | ---: | ---: | ---: |")
    for (variant, phase), rows in sorted(samples(map(Path, sys.argv[1:])).items()):
        name = ("down", "move", "up")[phase]
        values = [
            percentiles(e["at"] - e["sourceAt"] for e in rows),
            percentiles(e["frame"]["drawn"] - e["at"] for e in rows),
            percentiles(e["frame"]["drawn"] - e["sourceAt"] for e in rows),
            percentiles(e["verified"] - e["sourceAt"] for e in rows),
        ]
        print(f"| {variant} | {name} | {len(rows)} | " + " | ".join(values) + " |")
