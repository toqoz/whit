"""Track a single disposable Simulator and verify teardown without sending signals."""
from collections import Counter
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def output(*args, timeout=30):
    return subprocess.check_output(args, text=True, errors='replace', timeout=timeout,
                                   env={**os.environ, 'LC_ALL': 'C'})


def snapshot(requested=None):
    # Keep executable basenames in memory for ancestry checks only. Never log argv.
    table = {}
    selection = ['-axww']
    if requested is not None:
        pids = sorted({os.getpid(), *requested})
        selection = ['-ww', '-p', ','.join(map(str, pids))]
    for line in output('ps', *selection, '-o', 'pid=,ppid=,lstart=,comm=').splitlines():
        fields = line.split(None, 7)
        if len(fields) >= 7 and fields[0].isdigit() and fields[1].isdigit():
            name = os.path.basename(fields[7]) if len(fields) == 8 else ''
            table[int(fields[0])] = (int(fields[1]), ' '.join(fields[2:7]), name)
    if os.getpid() not in table:
        raise ValueError('Invalid process snapshot')
    return table


def simulator(table, guest, udid):
    pid = guest
    for _ in range(8):
        if pid <= 1 or pid not in table:
            break
        parent, _, name = table[pid]
        if name == 'launchd_sim':
            return pid
        pid = parent
    matches = []
    for pid, (_, _, name) in table.items():
        if name != 'launchd_sim':
            continue
        try:
            command = output('ps', '-ww', '-p', str(pid), '-o', 'command=')
        except subprocess.CalledProcessError:
            continue
        if f'/{udid}/'.lower() in command.lower():
            matches.append(pid)
    return matches[0] if len(matches) == 1 else None


def identify(udid, args):
    pids = {label: int(pid) for label, pid in (arg.split('=', 1) for arg in args)}
    if not pids or any(pid <= 1 or not k.isidentifier() for k, pid in pids.items()):
        raise ValueError('Expected label=PID')
    until = time.monotonic() + 45
    query = None if 'guest' in pids or 'bridge' in pids else list(pids.values())
    while True:
        try:
            table = snapshot(query)
        except subprocess.TimeoutExpired:
            if time.monotonic() >= until:
                raise
            continue
        if 'guest' in pids:
            pids['sim'] = simulator(table, pids['guest'], udid)
        if 'bridge' in pids:
            children = [pid for pid, (ppid, _, name) in table.items()
                        if ppid == pids['bridge'] and name == 'host']
            pids['host'] = children[0] if len(children) == 1 else None
        missing = [k for k, pid in pids.items() if pid not in table]
        if not missing:
            return pids, table
        if time.monotonic() >= until:
            raise ValueError(f'Missing process identities: {missing}')
        time.sleep(.2)


def check(out, udid, rows):
    result = dict(udid=udid, counts=Counter(r['label'] for r in rows), remaining=[],
                  device_absent=False, ok=False)
    deadline = time.monotonic() + 45
    while True:
        try:
            table = snapshot(r['pid'] for r in rows)
            result['remaining'] = sorted(r['label'] for r in rows
                                         if r['pid'] in table and table[r['pid']][1] == r['lstart'])
            devices = json.loads(output('xcrun', 'simctl', 'list', 'devices', '-j',
                                       timeout=max(.1, deadline-time.monotonic())))['devices']
            result['device_absent'] = not any(d['udid'].lower() == udid.lower()
                                              for group in devices.values() for d in group)
            result['ok'] = bool(rows) and not result['remaining'] and result['device_absent']
            result.pop('error', None)
        except (OSError, subprocess.SubprocessError, ValueError, KeyError) as error:
            result['error'] = type(error).__name__
        if result['ok'] or not rows or time.monotonic() >= deadline:
            break
        time.sleep(.3)
    (out/'cleanup.json').write_text(json.dumps(result, indent=2)+'\n')
    return 0 if result['ok'] else 1


def main(folder, udid, action, *args):
    out = Path(folder)
    with (out/'owned.json').open('a+') as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.seek(0)
        data = json.loads(f.read() or 'null') or dict(udid=udid, processes=[])
        if data['udid'] != udid:
            raise ValueError('Mismatched Simulator identity')
        rows = data['processes']
        if action == 'check':
            return check(out, udid, rows)
        if action != 'record':
            raise ValueError('Expected record or check')
        pids, table = identify(udid, args)
        for label, pid in pids.items():
            identity = dict(label=label, pid=pid, lstart=table[pid][1])
            if identity not in rows:
                rows.append(identity)
        f.seek(0)
        f.truncate()
        json.dump(data, f, indent=2)
        f.write('\n')
    if 'sim' in pids or 'host' in pids:
        print(pids.get('sim', pids.get('host')))
    return 0


if __name__ == '__main__':
    sys.exit(main(*sys.argv[1:]))
