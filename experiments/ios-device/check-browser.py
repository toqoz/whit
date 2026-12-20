"""Cross-check Chrome pointer events against UIKit's independent trace."""
import csv
import json
import math
import sys
from pathlib import Path

root = Path(sys.argv[1])
geometry = list(map(int, (root / 'geometry.txt').read_text().split()))
width, height, left, top, w, h = geometry
assert (width, height) == (1206, 2622) and (w, h) == (960, 576), geometry
assert 0 < left < width-w and 0 < top < height-h, geometry
trace = json.loads((root / 'browser.json').read_text())
with (root / 'touches.csv').open() as stream:
    points = [(phase, float(x), float(y)) for phase, stamp, x, y in csv.reader(stream)]

gestures = []
for phase, x, y in points:
    if phase == 'B':
        gestures.append([])
    gestures[-1].append((phase, x, y))

def check_diagonal(samples):
    # Require progress through both halves while contact is still down.
    first = False
    for x, y in samples:
        t = (x - .15) / .7
        assert abs(y - (.28 + .47 * t)) < .015, (x, y)
        if .08 < t < .48:
            first = True
        if first and .52 < t < .92:
            return
    raise AssertionError("Missing one or both intermediate sections")


modes = ['paced-320', 'paced-480', 'outside', 'outside-corner', 'lost-capture', 'continuous']
if any(i['mode'] == 'burst' for i in trace['inputs']):
    modes.append('burst')
assert len(gestures) == len(modes), [len(g) for g in gestures]
for mode, touches in zip(modes, gestures):
    inputs = [i for i in trace['inputs'] if i['mode'] == mode]
    phases = ''.join(t[0] for t in touches)
    assert phases == 'B' + 'M'*(len(touches)-2) + 'E', (mode, phases)
    if mode == 'burst':
        # Input samples may be coalesced. Both endpoints must reach UIKit.
        assert [i['phase'] for i in inputs if i['phase'] != 1] == [0, 2]
        pairs = [(touches[0], inputs[0]), (touches[-1], inputs[-1])]
    elif mode == 'continuous':
        assert len(touches) >= 4, touches
        check_diagonal([(x, y) for _, x, y in touches[1:-1]])
        check_diagonal([(f['x'], f['y']) for f in trace['pixels']
                        if f['mode'] == mode and f['color'] == 1 and f['drawn'] < inputs[-1]['at']])
        pairs = [(touches[0], inputs[0]), (touches[-1], inputs[-1])]
    else:
        assert len(inputs) == len(touches), (mode, phases, inputs)
        pairs = list(zip(touches, inputs))
    error = max(math.hypot(tx - req['x'], ty - req['y']) for (_, tx, ty), req in pairs)
    assert error < .01, (mode, error)
    print(f'{mode} UIKit {phases}, max checked coordinate error {error:.5f}')
print('PASS: real UIKit contacts, crop, two scales, out-of-bounds release and lost capture')
