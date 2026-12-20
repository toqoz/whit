"""Check one uninterrupted contact and independently captured display updates."""
import csv
from pathlib import Path
import sys

root = Path(sys.argv[1])
with (root / 'touches.csv').open() as file:
    events = [(kind, float(t), float(x), float(y)) for kind, t, x, y in csv.reader(file)]
phases = ''.join(event[0] for event in events)
print(f'UIKit received {len(events)} events: {phases}')
if len(events) < 14 or phases != 'B' + 'M' * (len(events) - 2) + 'E':
    sys.exit('Expected one uninterrupted drag with at least 12 moves')
if any(t[1] < s[1] for s, t in zip(events, events[1:])):
    sys.exit('Non-monotone touch timestamps')
# Anchors deliberately change direction to distinguish this from a canned swipe.
anchors = [(0.2, 0.4), (0.8, 0.4), (0.3, 0.6), (0.7, 0.6)]
def near(point, target):
    return all(abs(a-b) < 0.02 for a,b in zip(point, target))
if not near(events[0][2:], anchors[0]) or not near(events[-1][2:], anchors[-1]):
    sys.exit('Wrong initial or final touch')
cursor = iter(events)
for anchor in anchors:
    if not any(near(event[2:], anchor) for event in cursor):
        sys.exit(f'UIKit missed {anchor}')
with (root / 'frames.csv').open() as file:
    frames = [(color, float(x), float(y)) for color, x, y in csv.reader(file)]
live = [(x,y) for c,x,y in frames if c == 'G']
print(f'IOSurface: {len(live)} distinct live positions')
if not frames or frames[0][0] != 'B' or frames[-1][0] != 'R' or len(live) < 10:
    sys.exit('Expected ready, motion and release pixels')
cursor = iter(live)
for anchor in anchors:
    if not any(near(point, anchor) for point in cursor):
        sys.exit(f'Missing live frame at {anchor}')
if not near(frames[-1][1:], anchors[-1]):
    sys.exit('Wrong release pixels')
print(f'PASS: one drag, {len(events)-2} UIKit moves, {len(live)} visible positions, {events[-1][1]-events[0][1]:.3f}s')
