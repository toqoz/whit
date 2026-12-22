"""Print phase timings and count visible positions in one or more Android story trials."""
import json
import math
from pathlib import Path
import sys


def percentiles(values):
    ordered = sorted(values)
    if not ordered or any(not math.isfinite(x) or x < 0 for x in ordered):
        raise ValueError("Missing or invalid duration")
    return ' / '.join(f'{ordered[math.ceil(len(ordered)*p)-1]:.1f}' for p in (.5, .95))


def report(root):
    trace = json.loads((root/'browser.json').read_text())
    events = trace['inputs']
    frames = {f['seq']: f for f in trace['pixels']}
    paced = [e for e in events if e['mode'].startswith('paced-') and e['phase']==1]
    if len(paced) != 32 or trace['magenta']:
        raise ValueError("Incomplete drag or invalid crop")
    matched = [frames[e['seq']] for e in paced]
    if any(f['id'] != e['id'] or f['color'] != 1 for e,f in zip(paced,matched)):
        raise ValueError("Unexpected marker")
    print(root, len(events), 'inputs,', len(frames), 'recognized frames. p50 / p95 ms')
    for start,end in [('hid','sampled'),('sampled','encoded'),('ingress','sent'),('received','drawn')]:
        # Guest, bridge and page have separate clocks. Only take differences
        # on one clock at a time, even when they all report milliseconds.
        print(f'  {start} to {end}', percentiles(f[end]-f[start] for f in matched))
    for key in ('canvasMs','nextMs'):
        print(' ', key, percentiles(e[key] for e in paced))
    print('  event to canvas',percentiles(e['drawn']-e['sourceAt'] for e in paced))
    lifts = [e for e in events if e['phase']==2]
    if len(lifts) != 7 or any(frames[e['seq']]['color'] != 2 for e in lifts):
        raise ValueError("Missing orange markers")
    print('  lift to canvas', percentiles(e['canvasMs'] for e in lifts))
    print('  lift sample to encode', percentiles(frames[e['seq']]['encoded']-frames[e['seq']]['sampled'] for e in lifts))
    for mode in ('continuous','burst'):
        drag = [e for e in events if e['mode']==mode]
        down, *moves, up = drag
        if down['phase'] != 0 or up['phase'] != 2 or 'canvasMs' not in up:
            raise ValueError("Incomplete gesture")
        visible = [f for f in frames.values() if f['mode']==mode and f['color']==1
                   and moves[0]['at'] <= f['drawn'] < up['at'] and f['x']>.155]
        print(f"  {mode}: {len(moves)} moves, {len(visible)} changed positions before lift,"
              f" {up['at']-moves[0]['at']:.0f} ms, lift to orange {up['canvasMs']:.1f} ms")
    if (root/'session.json').exists():
        session = json.loads((root/'session.json').read_text())
        print('  remount', percentiles(session['remountMs']), session.get('compare'))
    for name in ['idle','cleanup']:
        if (root/(name+'.json')).exists():
            print(' ', name, json.loads((root/(name+'.json')).read_text()))


if __name__ == '__main__':
    for arg in sys.argv[1:]:
        report(Path(arg))
