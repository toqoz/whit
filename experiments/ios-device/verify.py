"""Check one uninterrupted contact and independently captured display updates."""
import csv
import math
from pathlib import Path
import sys


# Include direction changes so a straight swipe cannot pass.
ANCHORS = [(0.2, 0.4), (0.8, 0.4), (0.3, 0.6), (0.7, 0.6)]


def check_path(name, points):
    if (len(points) < 2 or math.dist(points[0], ANCHORS[0]) > 0.02
            or math.dist(points[-1], ANCHORS[-1]) > 0.02):
        sys.exit(f'{name}: wrong start or finish')
    cursor = iter(points)
    for (x, y), (u, v) in zip(ANCHORS, ANCHORS[1:]):
        # Check intermediate positions on every leg. Marker jitter at an
        # endpoint or repeated taps at the four anchors cannot satisfy this.
        for t in (0.25, 0.5, 0.75, 1.0):
            target = (x + (u - x) * t, y + (v - y) * t)
            radius = 0.02 if t == 1 else 0.05
            if not any(math.dist(point, target) < radius for point in cursor):
                sys.exit(f'{name}: missed {target} or positions out of order')


root = Path(sys.argv[1])
with (root / 'touches.csv').open() as file:
    events = [(kind, float(t), float(x), float(y)) for kind, t, x, y in csv.reader(file)]
phases = ''.join(event[0] for event in events)
print(f'UIKit received {len(events)} events: {phases}')
if len(events) < 14 or phases != 'B' + 'M' * (len(events) - 2) + 'E':
    sys.exit('Expected one uninterrupted drag with at least 12 moves')
if any(t[1] < s[1] for s, t in zip(events, events[1:])):
    sys.exit('Non-monotone touch timestamps')
check_path('UIKit', [event[2:] for event in events])

with (root / 'frames.csv').open() as file:
    frames = [(color, float(x), float(y)) for color, x, y in csv.reader(file)]
live = [(x, y) for c, x, y in frames if c == 'G']
print(f'Captured image: {len(set(live))} distinct live positions')
if not frames or ''.join(f[0] for f in frames) != 'B' + 'G' * len(live) + 'R':
    sys.exit('Expected ready, motion and release pixels')
check_path('Captured image', live)
if math.dist(frames[-1][1:], ANCHORS[-1]) > 0.02:
    sys.exit('Wrong release pixels')
elapsed = events[-1][1] - events[0][1]
print(f'PASS: one drag, {len(events)-2} UIKit moves, {len(set(live))} visible positions, {elapsed:.3f}s')
