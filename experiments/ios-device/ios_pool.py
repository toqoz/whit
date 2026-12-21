"""Keep one stopped iPhone only between trials of a single Stories benchmark."""
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import time
import uuid

from ios_tools import DEVICE, listing, valid_list


def sim(*args):
    return subprocess.check_output(['xcrun', 'simctl', *args], text=True, timeout=90).strip()


def inventory():
    # The service can briefly stop responding during shutdown. Repeat
    # only the read, without inferring anything from an empty response.
    for attempt in range(3):
        if attempt:
            print('Retrying simctl list devices', file=sys.stderr)
            time.sleep(attempt)
        devices = listing(os.environ, 'devices')
        if isinstance(devices, dict) and devices and all(
                valid_list(group, 'udid') for group in devices.values()):
            return devices
    raise RuntimeError('Could not verify benchmark iPhone')


def inspect(record, runtime=None):
    # Never accept a device name, a simctl alias or a UDID alone as authority.
    item = json.loads(record.read_text())
    name, udid = item['name'], item['udid']
    if (str(uuid.UUID(udid)) != udid.lower() or not re.fullmatch(r'Whit Trial [0-9a-f]{32}', name)
            or (runtime and item['runtime'] != runtime)):
        raise RuntimeError('Invalid benchmark iPhone identity')
    for version, entries in inventory().items():
        for d in entries:
            if d['udid'].lower() == udid.lower():
                if version != item['runtime'] or d['name'] != name:
                    raise RuntimeError(f'Refusing to use mismatched iPhone {udid}')
                return udid, d['state']
    return udid, None


def acquire(pool, trial, runtime):
    seed = pool/'seed.json'
    name = 'Whit Trial ' + secrets.token_hex(16)
    if trial == 'seed':
        command = ('create', name, DEVICE, runtime)
    else:
        udid, state = inspect(seed, runtime)
        if state != 'Shutdown':
            raise RuntimeError(f'Benchmark iPhone {udid} is not shut down')
        if trial in ('warm', 'prepared'):
            return udid
        if trial != 'clone':
            raise RuntimeError('Unknown benchmark trial')
        command = ('clone', udid, name)
    # Reserve the record before creation. The shell masks signals through
    # this handoff so the outer benchmark can always clean up the new UDID.
    path = pool/(trial+'.json')
    with path.open('x') as record:
        lost = None
        try:
            udid = str(uuid.UUID(sim(*command))).upper()
        except (OSError, subprocess.SubprocessError, ValueError) as error:
            # CoreSimulator can lose a reply after creating the device.
            # Use the random name generated here only to recover a unique
            # identity for teardown. Never boot it or repeat the command.
            print(f'Checking for an incomplete {command[0]} of {name}', file=sys.stderr)
            entries = inventory().get(runtime, [])
            matches = [d for d in entries if d.get('name') == name and
                       d.get('deviceTypeIdentifier') == DEVICE]
            if len(matches) != 1:
                path.unlink()
                raise
            udid = str(uuid.UUID(matches[0]['udid'])).upper()
            lost = error
        try:
            json.dump(dict(name=name, udid=udid, runtime=runtime), record)
            record.flush()
        except OSError:
            sim('delete', udid)
            path.unlink()
            raise
        if lost:
            raise lost
    return udid


def resume(pool, udid, docs):
    # Use only the exact app container seen before the previous shutdown.
    # Never fall back to a new installation in a retained-app measurement.
    record = pool/'retained.json'
    previous = json.loads(record.read_text())
    if (not docs.is_dir() or docs.is_symlink() or
            previous != dict(udid=udid, docs=str(docs.resolve()))):
        raise RuntimeError('The retained Stories container changed')
    record.unlink()
    # The app appends to guest.csv, and an old geometry file would make the
    # bridge appear ready before the new UIKit process laid out its view.
    for name in ('switch', 'session.txt', 'geometry.txt', 'touches.csv', 'guest.csv', 'draw.csv'):
        (docs/name).unlink(missing_ok=True)


def stopped(pool, out, udid, removed, retained=None):
    device, state = inspect(pool/'seed.json')
    ok = device == udid and state == 'Shutdown' and (removed or retained is not None)
    if ok and retained is not None:
        if removed or not retained.is_dir() or retained.is_symlink():
            raise RuntimeError('Missing retained Stories container')
        with (pool/'retained.json').open('x') as record:
            json.dump(dict(udid=udid, docs=str(retained.resolve())), record)
    (Path(out)/'cleanup.json').write_text(json.dumps(dict(
        udid=udid, state=state, uninstalled=removed, retained=retained is not None, ok=ok))+'\n')
    if not ok:
        raise RuntimeError(f'Could not verify fixture cleanup and shutdown of {udid}')


def delete(record):
    if not record.exists():
        return
    udid, state = inspect(record)
    if state is not None:
        if state != 'Shutdown':
            sim('shutdown', udid)
        sim('delete', udid)
        if inspect(record)[1] is not None:
            raise RuntimeError(f'Benchmark iPhone {udid} still present')
    print(f'[ios] OK  Removed benchmark iPhone {udid}', flush=True)


if __name__ == '__main__':
    action, root, *args = sys.argv[1:]
    pool = Path(root)
    if (not pool.is_absolute() or not pool.is_dir() or pool.is_symlink()
            or pool.stat().st_uid != os.getuid() or pool.stat().st_mode & 0o077):
        sys.exit('Expected a private benchmark directory')
    if action == 'delete':
        try:
            delete(pool/'clone.json')
        finally:
            delete(pool/'seed.json')
    elif action == 'resume':
        resume(pool, args[0], Path(args[1]))
    elif action == 'stopped':
        stopped(pool, args[0], args[1], args[2] == '1', Path(args[3]) if args[2] == 'keep' else None)
    else:
        print(acquire(pool, action, args[0]))
