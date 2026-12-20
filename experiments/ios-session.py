"""Recheck a completed session artifact and report matched trials and idle costs."""
import argparse
import csv
import json
import math
from pathlib import Path
from statistics import median


def check(condition, message):
    if not condition:
        raise ValueError(message)


def series(values):
    return f'{median(values):.1f} ({min(values):.1f}–{max(values):.1f})'


def verify(data, frames):
    trials = data['trials']
    check([t['kind'] for t in trials] == ['initial'] + [
        'restart' if k == 'A' else 'remount' for k in 'ABBABAAB'], 'Unexpected order')
    seen = set()
    last_time = 0
    for i, trial in enumerate(trials):
        if trial['kind'] == 'remount':
            prev = trials[i-1]
            check(trial['pid'] == prev['pid'] and trial['mounted'] == prev['mounted']+1, 'Wrong remount')
        else:
            check(trial['pid'] not in seen and trial['mounted'] == 1, 'Wrong launch')
            seen.add(trial['pid'])
        check(len(trial['touches']) == 3, 'Incomplete drag')
        for phase, t in enumerate(trial['touches']):
            check(t['id'] == 3*i + phase+1 and t['phase'] == phase, 'Contact order')
            check(last_time < t['hid'] <= t['guest'] <= t['display'], 'Incorrect clock order')
            check(math.isclose(t['display']-t['hid'], t['ms']), 'Inconsistent latency')
            check(any(float(f['display']) == t['display']
                      and f['color'] == ('R' if phase == 2 else 'G')
                      and abs(float(f['x'])-t['x']*320)<2
                      and abs(float(f['y'])-t['y']*192)<2 for f in frames), 'Unmatched marker')
            last_time = t['display']
    stress = data['stress']
    a, b = stress['before'], stress['after']
    check(a['pid'] == b['pid'] == trials[-1]['pid'], 'Wrong stress PID')
    check(b['mounted']-a['mounted'] == 100 and b['released'] == b['mounted']-1, 'Retained views')
    check(all(data['idle'][name]['guest']['pid'] == b['pid'] for name in ('used','remounted','settled')),
          'Changed PID during resource sample')


def report(folder):
    data = json.loads((folder/'session.json').read_text())
    cleanup = json.loads((folder/'cleanup.json').read_text())
    check(cleanup['ok'] and cleanup['device_absent'] and not cleanup['remaining'], 'Cleanup failed')
    with (folder/'watch.csv').open() as f:
        verify(data, list(csv.DictReader(f)))
    print(folder, 'verified 27 contacts, 100 remounts and teardown', cleanup['counts'])
    print('Median (min–max), ms. Switch / first press / drag / lift')
    for mode in ('restart','remount'):
        rows = [t for t in data['trials'] if t['kind'] == mode]
        print(mode, series([t['readyMs'] for t in rows]),
              *(series([t['touches'][p]['ms'] for t in rows]) for p in range(3)))
    print('End footprint MiB / CPU % of one core. Simulator includes guest.')
    for name,sample in data['idle'].items():
        def metric(group):
            g = sample.get(group)
            return f"{g['end_mib']:.1f}/{g['cpu_pct']:.2f}" if g else '—'
        print(name, *(f'{k}={metric(k)}' for k in ('sim','guest','host','bridge','browser')),
              'pressure', sample['system']['pressure_peak'], 'sim misses', sample['sim']['missing'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folders', type=Path, nargs='+')
    for folder in parser.parse_args().folders:
        report(folder)
