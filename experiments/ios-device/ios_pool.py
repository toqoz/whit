"""Track owned iPhones and retained Stories fixtures."""
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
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
    raise RuntimeError('Could not verify Stories iPhone')


def publish(path, item, *, exclusive=False):
    # Keep the previous complete record on disk until the new one is ready.
    with tempfile.TemporaryDirectory(dir=path.parent) as scratch:
        tmp = Path(scratch)/path.name
        tmp.write_text(json.dumps(item))
        if exclusive:
            os.link(tmp, path)
        else:
            tmp.replace(path)


def recover(record, item):
    # A lost create reply can be followed by a lost inventory reply. Leave
    # the pending random identity in place until the service answers.
    name, runtime = item['name'], item['runtime']
    if not re.fullmatch(r'Whit (?:Trial|Stories) [0-9a-f]{32}', name):
        raise RuntimeError('Invalid pending iPhone name')
    matches = [d for d in inventory().get(runtime, []) if d.get('name') == name
               and d.get('deviceTypeIdentifier') == DEVICE]
    if not matches:
        record.unlink()
        return False
    if len(matches) != 1:
        raise RuntimeError(f'Ambiguous pending iPhone {name}')
    publish(record, dict(item, udid=str(uuid.UUID(matches[0]['udid'])).upper()))
    return True


def inspect(record, runtime=None):
    # Never accept a device name, a simctl alias or a UDID alone as authority.
    item = json.loads(record.read_text())
    name, udid = item['name'], item['udid']
    if (str(uuid.UUID(udid)) != udid.lower() or not re.fullmatch(r'Whit (?:Trial|Stories) [0-9a-f]{32}', name)
            or (runtime and item['runtime'] != runtime)):
        raise RuntimeError('Invalid Stories iPhone identity')
    for version, entries in inventory().items():
        for d in entries:
            if d['udid'].lower() == udid.lower():
                if version != item['runtime'] or d['name'] != name or d.get('deviceTypeIdentifier', DEVICE) != DEVICE:
                    raise RuntimeError(f'Refusing to use mismatched iPhone {udid}')
                return udid, d['state']
    return udid, None


def acquire(pool, trial, runtime, *, prefix='Whit Trial'):
    if prefix not in ('Whit Trial', 'Whit Stories'):
        raise ValueError('Invalid Stories iPhone prefix')
    seed = pool/'seed.json'
    name = prefix + ' ' + secrets.token_hex(16)
    if trial == 'seed':
        command = ('create', name, DEVICE, runtime)
    else:
        udid, state = inspect(seed, runtime)
        if trial == 'hot':
            if state != 'Booted':
                raise RuntimeError(f'Benchmark iPhone {udid} is not booted')
            return udid
        if state != 'Shutdown':
            raise RuntimeError(f'Benchmark iPhone {udid} is not shut down')
        if trial in ('warm', 'prepared', 'direct'):
            return udid
        if trial != 'clone':
            raise RuntimeError('Unknown benchmark trial')
        command = ('clone', udid, name)
    # Reserve the random device identity before creation. The shell masks
    # signals through this handoff. Never retry a create or clone command.
    path = pool/(trial+'.json')
    pending = dict(name=name, runtime=runtime, udid=None)
    publish(path, pending, exclusive=True)
    try:
        udid = str(uuid.UUID(sim(*command))).upper()
    except (OSError, subprocess.SubprocessError, ValueError):
        print(f'Checking for an incomplete {command[0]} of {name}', file=sys.stderr)
        recover(path, pending)
        raise
    publish(path, dict(pending, udid=udid))
    return udid


def container_id(udid, docs):
    if not docs.is_absolute() or not docs.is_dir() or docs.is_symlink() or docs.name != 'Documents':
        raise RuntimeError('Missing retained Stories container')
    info = docs.stat()
    return dict(udid=udid, docs=str(docs.resolve()), device=info.st_dev, inode=info.st_ino)


def resume(pool, udid, docs=None):
    # Use only the exact app container seen in the previous trial.
    # Never fall back to a new installation in a retained-app measurement.
    record = pool/'retained.json'
    previous = json.loads(record.read_text())
    if docs is None:
        docs = Path(previous['docs'])
    if previous != container_id(udid, docs):
        raise RuntimeError('The retained Stories container changed')
    record.unlink()
    return docs


def clear_session(docs):
    # Clear only the just-stopped fixture's files. Never unlink files
    # using a path read from the handoff record in the next trial.
    for name in ('switch', 'session.txt', 'stories.json', 'geometry.txt', 'touches.csv', 'guest.csv', 'draw.csv'):
        (docs/name).unlink(missing_ok=True)


def stopped(pool, out, udid, removed, retained=None, *, booted=False):
    # The fixture process must stop even if the device stays booted.
    device, state = inspect(pool/'seed.json')
    expected = 'Booted' if booted else 'Shutdown'
    ok = device == udid and state == expected and (retained is not None or (removed and not booted))
    if ok and retained is not None:
        if removed:
            raise RuntimeError('Cannot retain an uninstalled fixture')
        identity = container_id(udid, retained)
        clear_session(retained)
        with (pool/'retained.json').open('x') as record:
            json.dump(identity, record)
    (Path(out)/'cleanup.json').write_text(json.dumps(dict(
        udid=udid, state=state, uninstalled=removed, retained=retained is not None, ok=ok))+'\n')
    if not ok:
        raise RuntimeError(f'Could not verify fixture cleanup and {expected} state for {udid}')


def delete(record):
    if not record.exists():
        return
    item = json.loads(record.read_text())
    if item['udid'] is None and not recover(record, item):
        return
    udid, state = inspect(record)
    # An interrupted hot trial may leave the device running. If the service
    # loses a reply, verify the transition before proceeding.
    if state not in (None, 'Shutdown'):
        try:
            sim('shutdown', udid)
        except (OSError, subprocess.SubprocessError):
            _, state = inspect(record)
            if state not in (None, 'Shutdown'):
                raise
    if state is not None:
        try:
            sim('delete', udid)
        except (OSError, subprocess.SubprocessError) as error:
            print(f'Checking for an incomplete deletion of {udid}: {error}', file=sys.stderr)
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
        print(resume(pool, args[0], Path(args[1]) if len(args) > 1 else None))
    elif action in ('stopped', 'running'):
        stopped(pool, args[0], args[1], args[2] == '1', Path(args[3]) if args[2] == 'keep' else None,
                booted=action == 'running')
    else:
        print(acquire(pool, action, args[0]))
