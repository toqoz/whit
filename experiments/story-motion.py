"""Match open-loop browser gestures to distinct canvas positions on either platform."""
import json
import math
from pathlib import Path
import sys


def measure(trace, mode):
    inputs = [e for e in trace['inputs'] if e['mode'] == mode]
    if (len(inputs) < 3 or inputs[0]['phase'] != 0 or inputs[-1]['phase'] != 2
            or 'canvasMs' not in inputs[-1] or any(e['phase'] != 1 for e in inputs[1:-1])):
        raise ValueError(f'Incomplete gesture: {mode}')
    # Both of browser-test.mjs's open-loop paths are monotone. Each midpoint
    # must be far enough from its neighbors for the match to be unambiguous.
    def distance(a, b):
        return math.hypot(960*(a['x']-b['x']), 576*(a['y']-b['y']))

    for a, b in zip(inputs, inputs[1:-1]):
        if b['x'] <= a['x'] or b['y'] <= a['y'] or distance(a, b) <= 4:
            raise ValueError('Overlapping or non-monotone waypoints')
    delays = {}
    mismatched = 0
    for frame in trace['pixels']:
        if (frame['mode'] != mode or frame['color'] != 1
                or frame['drawn'] >= inputs[-1]['at']):
            continue
        event = min(inputs[:-1], key=lambda e: distance(frame, e))
        if distance(frame, event) > 2 or event['at'] > frame['drawn']:
            raise ValueError(f"Unmatched marker in frame {frame['seq']}")
        if event['phase'] == 0 or event['id'] in delays:
            continue
        delays[event['id']] = frame['drawn']-event['at']
        mismatched += int(event['id'] != frame['id'])
    values = sorted(delays.values())
    if not values:
        raise ValueError('No intermediate positions before lift')
    p50, p95 = (values[math.ceil(len(values)*q)-1] for q in (.5, .95))
    return (f'{mode}: {len(values)}/{len(inputs)-2} moves before lift, '
            f'p50 / p95 {p50:.1f} / {p95:.1f} ms, {mismatched} different dispatch IDs')


if __name__ == '__main__':
    if not sys.argv[1:]:
        sys.exit('Pass one or more directories containing browser.json')
    for root in map(Path, sys.argv[1:]):
        trace = json.loads((root/'browser.json').read_text())
        for mode in ('continuous', 'burst'):
            print(root, measure(trace, mode))
