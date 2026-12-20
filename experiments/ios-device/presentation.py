"""Verify one real contact at a time. Use the host HID call as the common origin."""
import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def read_csv(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def check_gesture(rows, gestures, log):
    require(len(rows) == len(gestures) == len(log), f'row counts: {len(rows)}, {len(gestures)}, {len(log)}')
    for i, (r, g, touch) in enumerate(zip(rows, gestures, log), 1):
        phase, x, y = int(g['phase']), int(g['x']), int(g['y'])
        require(r['id'] == i and r['phase'] == phase and touch[0] == 'BME'[phase], f'phase/ID at {i}')
        for actual, expected, length in [('x', x, 320), ('y', y, 192)]:
            require(abs(r[actual] * length - expected) < 1.1, f'driver {actual} at {i}')
            got = float(touch[2 if actual == 'x' else 3])
            require(abs(got * length - expected) < 1.5, f'UIKit {actual} at {i}')
        require(0 < r['hid'] <= r.get('sampled', math.inf) and (i == 1 or rows[i-2]['hid'] < r['hid']), f'clock at {i}')


def window_matches(rows, frames):
    # Reject stale frames, duplicates and frames from the next input. No nearest-
    # time substitution, even when the watcher skipped the requested position.
    times = []
    for i, r in enumerate(rows):
        until = rows[i+1]['hid'] if i + 1 < len(rows) else math.inf
        color = 'R' if r['phase'] == 2 else 'G'
        matches = [float(f['display']) for f in frames
                   if f['color'] == color and r.get('sampled', r['hid']) <= float(f['display']) < until
                   and abs(float(f['x']) - r['x'] * 320) < 2
                   and abs(float(f['y']) - r['y'] * 192) < 2]
        times.append(min(matches, default=None))
    return times


def distribution(samples):
    data = sorted(v for v in samples if v is not None)
    result = {'count': len(data), 'total': len(samples)}
    if data:
        require(all(math.isfinite(v) for v in data), 'non-finite duration')
        result.update(p50=round(median(data), 3), p95=round(data[math.ceil(.95*len(data))-1], 3),
                      max=round(data[-1], 3))
    return result


def clock_bounds(rows):
    # Offset = host clock - performance.now(). The bridge cannot receive
    # before the handler, and the browser cannot receive before the bridge
    # sends. Intersect all such intervals for a short, awake session.
    low = max(r['sent'] - r['received'] for r in rows)
    high = min(r['ingress'] - r['at'] for r in rows)
    return (low, high) if low <= high else None


def analyze(path, require_watch=False):
    web = (path/'web.json').exists()
    plain = False
    if web:
        data = json.loads((path/'web.json').read_text())
        require(not data.get('error') and data.get('released'), 'incomplete web test')
        rows = data['rows']
        plain = data.get('plain', False)
    else:
        rows = [{k:float(v) for k,v in r.items()} for r in read_csv(path/'metal.csv')]
        require(rows and rows[0]['id'] == 0, 'initial Metal drawable')
        rows = rows[1:]
    gestures = read_csv(HERE/'gesture.csv')
    with (path/'guest.csv').open() as f:
        guest_trace = list(csv.reader(f))
    check_gesture(rows, gestures, guest_trace)
    with (path/'touches.csv').open() as f:
        check_gesture(rows, gestures, list(csv.reader(f)))
    frames = read_csv(path/'watch.csv') if (path/'watch.csv').exists() else []
    window = window_matches(rows, frames)
    print(path.name, 'window matches', len(rows) - window.count(None), '/', len(rows))
    results = {'window':window}
    timings = []
    bounds = clock_bounds(rows) if web and all('sent' in r for r in rows) else None
    if bounds:
        results['clock_bounds_ms'] = bounds
        print(f'  browser to host offset interval width {bounds[1]-bounds[0]:.3f} ms')
    for r, display, touch in zip(rows, window, guest_trace):
        guest = float(touch[1])
        common = dict(hid_guest=guest-r['hid'], guest_window=None if display is None else display-guest)
        if web and bounds:
            require(r['sourceAt'] is not None and r['sourceAt'] <= r['at']+.2, 'event time')
            common.update(event_window_low=None if display is None else display-r['sourceAt']-bounds[1],
                          event_window_high=None if display is None else display-r['sourceAt']-bounds[0])
        if plain:
            timings.append(dict(common, hid_window=None if display is None else display-r['hid']))
            continue
        hid, sample, shown = r['hid'], r['sampled'], r['presented']
        t = {'hid_sample':sample-hid, 'hid_window':None, 'sample_window':None}
        if display is not None:
            t.update(hid_window=display-hid, sample_window=display-sample)
        if web:
            require(0 < r['ingress'] <= hid and sample <= r['sent'], 'host clock order')
            require(r['sourceAt'] <= r['at']+.2 and r['at'] <= r['received'] <= r['drawn'], 'browser clock order')
            t.update(event_canvas=r['drawn']-r['sourceAt'], handler_canvas=r['drawn']-r['at'],
                     event_element=None if not shown else shown-r['sourceAt'],
                     canvas_element=None if not shown else shown-r['drawn'])
        else:
            require(sample <= r['acquired'] <= r['submitted'], f'drawable {r["id"]} clock order')
            if shown:
                require(shown >= r['submitted'], 'premature presentation timestamp')
            t.update(hid_metal=shown-hid if shown else None, sample_submit=r['submitted']-sample,
                     submit_metal=shown-r['submitted'] if shown else None,
                     metal_window=None if display is None or not shown else display-shown)
        timings.append({**common, **t})
    warm = next(i for i, g in enumerate(gestures) if i and int(g['phase']) == 0)
    results['cold_press'] = timings[0]
    for name, phase in [('warm',None), ('press',0), ('move',1), ('lift',2)]:
        series = [t for r,t in zip(rows[warm:],timings[warm:]) if phase is None or r['phase'] == phase]
        results[name] = {k:distribution([t[k] for t in series]) for k in series[0]}
    (path/'presentation.json').write_text(json.dumps(results,indent=2)+'\n')
    for k,d in results['warm'].items():
        print(f"  {k:17s} {d['count']:2d}/{d['total']}  median {d.get('p50')}  p95 {d.get('p95')} ms")
    if require_watch or plain:
        require(None not in window, f'missing window IDs {[i+1 for i,v in enumerate(window) if v is None]}')
    return results


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path)
    parser.add_argument('--require-watch', action='store_true')
    args = parser.parse_args()
    passes = sorted(p for p in args.folder.iterdir() if p.is_dir() and p.name.split('-')[-1] in ('metal', 'web', 'plain'))
    for directory in passes or [args.folder]:
        analyze(directory, args.require_watch)
