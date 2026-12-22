"""One privately owned, stopped Stories iPhone."""
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

import ios_pool

HERE = Path(__file__).resolve().parent
PREFIX = 'Whit Stories'


@contextmanager
def locked():
    base = os.environ.get('WHIT_STORIES_IOS_CACHE')
    root = Path(base)/'whit-stories-ios' if base else Path.home()/'Library/Application Support/whit/stories/ios'
    if not root.is_absolute() or root.is_symlink() or (base and Path(base).is_symlink()):
        raise RuntimeError('Expected an absolute, private Stories cache directory')
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.stat().st_uid != os.getuid() or root.stat().st_mode & 0o077:
        raise RuntimeError(f'Expected a private Stories cache directory: {root}')
    # Keep the same lock inode even when cleaning the device.
    with (root/'lock').open('a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError('Stories iPhone in use. Stop the other viewer or use --fresh.') from None
        yield root


def select(pool, runtime=None):
    """Return the matching stopped device, or forget a confirmed deletion."""
    seed = pool/'seed.json'
    record = json.loads(seed.read_text()) if seed.exists() else None
    if record is not None:
        if not record['name'].startswith(PREFIX + ' '):
            raise RuntimeError('Not a Stories cache device')
        if record['udid'] is None and not ios_pool.recover(seed, record):
            record = None
    if record is not None:
        udid, state = ios_pool.inspect(seed)
        if state == 'Shutdown':
            if runtime == record['runtime'] and record['udid'] is not None:
                return udid
            # A clean, a runtime change or an interrupted creation.
            ios_pool.sim('delete', udid)
            if ios_pool.inspect(seed)[1] is not None:
                raise RuntimeError(f'Could not verify removal of Stories iPhone {udid}')
            print(f'Removed Stories iPhone {udid}', file=sys.stderr)
        elif state is not None:
            raise RuntimeError(f'Stories iPhone {udid} is {state}. Shut it down or use --fresh.')
        (pool/'fixture.json').unlink(missing_ok=True)
        seed.unlink()
    if runtime:
        return ios_pool.acquire(pool, 'seed', runtime, prefix=PREFIX)


def digest(directory, names, *inputs):
    h = hashlib.sha256(json.dumps(inputs).encode())
    for name in names:
        h.update(hashlib.sha256((directory/name).read_bytes()).digest())
    return h.hexdigest()


def host(pool, xcode, macos, *flags):
    """Return the Mac host for these exact inputs, compiling it at most once."""
    key = digest(HERE, ('Host.m', 'Live.h', 'Metal.h'), xcode, macos, os.uname().machine,
                 os.environ['DEVELOPER_DIR'], *flags)
    path = pool/('host-'+key)
    if not path.is_file():
        forget_host(pool)
        # An interrupted build never gets the final name. The caller holds
        # the cache lock or owns the benchmark pool.
        partial = pool/'host-partial'
        subprocess.run(['xcrun', '--sdk', 'macosx', 'clang', *flags, 'Host.m', '-o', partial],
                       cwd=HERE, stdout=sys.stderr, check=True)
        partial.replace(path)
    return path


def forget_host(pool):
    for path in pool.glob('host-*'):
        path.unlink()


def acquire(pool, out, runtime, *flags):
    key = digest(HERE, ('Fixture.m', 'LivePad.h', 'Stories.swift', 'run.sh'), runtime, os.uname().machine,
                 os.environ['DEVELOPER_DIR'], *flags)
    udid = select(pool, runtime)
    (out/'inputs').write_text(key)
    # A failed launch cannot hand off a reusable fixture. Only a verified
    # shutdown writes another manifest, and each output directory is fresh.
    saved = pool/'fixture.json'
    if saved.exists():
        try:
            previous = json.loads(saved.read_text())
        except ValueError:
            previous = None
        saved.unlink()
        if isinstance(previous, dict) and previous.get('inputs') == key:
            (out/'expected.json').write_text(json.dumps(previous))
    return udid


def verify(out, udid, docs, bundle, installing):
    # Both paths come from simctl on this boot. Never act on a saved path.
    current = dict(inputs=(out/'inputs').read_text(), container=ios_pool.container_id(udid, docs),
                   app=digest(bundle, ('Pad', 'Info.plist')))
    if not installing and current != json.loads((out/'expected.json').read_text()):
        return False
    ios_pool.clear_session(docs)
    (out/'verified.json').write_text(json.dumps(current))
    return True


def stopped(pool, out, udid, docs, fresh):
    device, state = ios_pool.inspect(pool/'seed.json')
    if device != udid or state != 'Shutdown':
        raise RuntimeError(f'Could not verify shutdown of Stories iPhone {udid}')
    if (out/'verified.json').is_file():
        verified = json.loads((out/'verified.json').read_text())
        if verified['container'] != ios_pool.container_id(udid, docs):
            raise RuntimeError('Stories container changed before shutdown')
        ios_pool.clear_session(docs)
        if fresh:
            ios_pool.publish(pool/'fixture.json', verified)
    elif fresh:
        raise RuntimeError('Missing verification for the installed fixture')
    (out/'cleanup.json').write_text(json.dumps(dict(
        udid=udid, state=state, retained=fresh, ok=fresh)))


def run(pool, out):
    # The viewer signals our entire process group. Keep the lock until
    # the shell has finished its shutdown trap, including on Ctrl+C.
    stopping = False

    def stop(*_):
        nonlocal stopping
        stopping = True

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, stop)
    env = dict(os.environ, WHIT_STORIES_IOS_POOL=str(pool))
    with subprocess.Popen(['bash', HERE/'run.sh', out], env=env) as child:
        if stopping:
            child.terminate()
        return child.wait()


def main(action, *args):
    if action in ('clean', 'run'):
        with locked() as pool:
            if action == 'clean':
                select(pool)
                forget_host(pool)
                print('[ios] OK  Stories iPhone cache cleared')
                return 0
            return run(pool, *args)
    if action == 'host':
        print(host(Path(args[0]), *args[1:]))
        return 0
    pool = Path(os.environ['WHIT_STORIES_IOS_POOL'])
    out = Path(args[0])
    if action == 'acquire':
        print(acquire(pool, out, *args[1:]))
    elif action == 'verify':
        return int(not verify(out, args[1], Path(args[2]), Path(args[3]), args[4] == 'install'))
    elif action == 'stopped':
        stopped(pool, out, args[1], Path(args[2]), args[3] == '1')
    else:
        raise ValueError('Unknown Stories cache command')


if __name__ == '__main__':
    try:
        sys.exit(main(*sys.argv[1:]))
    except (OSError, KeyError, TypeError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        sys.exit(f'Stories iPhone: {error}')
