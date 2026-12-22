"""Show native iOS and Android components side by side in a local browser page."""
import argparse
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
from select import select
import signal
from socket import socketpair
from socketserver import TCPServer
import subprocess
import sys
import tempfile
import threading
import time

from stories_probe import PLATFORMS, diagnose, environment

HERE = Path(__file__).resolve().parent
WEB = HERE / 'web'
STORY = re.compile(r'[a-z0-9]+(?:-[a-z0-9]+)*')
ENDPOINT = re.compile(r'http://127\.0\.0\.1:([0-9]{1,5})/[0-9a-f]{32}/')


def manifest(text):
    """Read the stories an app offers, keeping only the fields the page shows."""
    items = json.loads(text)
    if not isinstance(items, list):
        raise ValueError('Expected a list of stories')
    stories = {}
    for item in items:
        fields = [item[key] for key in ('id', 'title', 'framework')]
        story, title, framework = fields
        if not all(isinstance(value, str) and 0 < len(value) <= 48 for value in fields) or \
                not STORY.fullmatch(story) or story in stories:
            raise ValueError(f'Invalid story {story!r}')
        stories[story] = dict(id=story, title=title, framework=framework)
    return list(stories.values())


class LoopbackServer(ThreadingHTTPServer):
    def server_bind(self):
        # We advertise the bound IPv4 literal. HTTPServer's reverse lookup
        # can block startup before the viewer even prints its address.
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


class Viewer(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass  # The request path is the session capability.

    def do_GET(self):
        path = self.path.partition('?')[0]
        status, kind, body = 200, 'text/plain', b''
        if self.headers.get_all('Host') != [self.server.authority]:
            status = 403
        elif path == self.server.prefix:
            kind = 'text/html'
            body = (WEB / 'index.html').read_bytes()
        elif path == self.server.prefix + 'app.js':
            kind = 'text/javascript'
            body = (WEB / 'app.js').read_bytes()
        elif path == self.server.prefix + 'sessions':
            kind = 'application/json'
            body = json.dumps(self.server.sessions.copy()).encode()
        elif path == self.server.prefix + 'stories':
            kind = 'application/json'
            body = json.dumps(self.server.stories.copy()).encode()
        else:
            status = 404
        self.send_response(status)
        self.send_header('Content-Type', kind + '; charset=utf-8')
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Referrer-Policy', 'same-origin')
        self.send_header('X-Content-Type-Options', 'nosniff')
        self.send_header('Cross-Origin-Resource-Policy', 'same-origin')
        self.send_header('Content-Security-Policy',
                         "default-src 'self'; connect-src 'self' ws://127.0.0.1:*; "
                         "style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; "
                         "base-uri 'none'; form-action 'none'; object-src 'none'")
        self.end_headers()
        self.wfile.write(body)


def stop_group(proc, sig):
    # Each launcher owns a new process group. Let its traps delete the device.
    try:
        os.killpg(proc.pid, sig)
    except ProcessLookupError:
        pass


def run(server, work, commands, platforms, env, smoke, timings=None):
    env['WHIT_VIEWER_ORIGIN'] = 'http://' + server.authority
    build = commands is None and not env.get('WHIT_BRIDGE')
    apksim = commands is None and 'android' in platforms and env.get('WHIT_STORIES_APKSIM') == '1'
    reuse_ios = commands is None and 'ios' in platforms and env.get('WHIT_STORIES_REUSE_IOS') == '1'
    if commands is None:
        commands = {p: ['bash', HERE / p / 'run.sh', work / p] for p in platforms}
        if reuse_ios:
            commands['ios'] = [sys.executable, HERE/'ios/ios_cache.py', 'run', work/'ios']
        if apksim:
            commands['android'] = [sys.executable, HERE/'android/apksim.py', work/'android']

    server.sessions = {p: None if p in commands else False for p in PLATFORMS}
    # Each app reports its list before its endpoint, so a live side is complete.
    server.stories = {p: [] for p in PLATFORMS}
    # Sleep until actual HTTP traffic, a process exit or a stop signal. In
    # particular, there is no periodic work while both previews are idle.
    reader, writer = socketpair()
    writer.setblocking(False)
    server.timeout = 0
    status = 1

    def mark(key):
        if timings is not None:
            timings.setdefault(key, round(time.monotonic() - started, 3))

    def wake():
        try:
            writer.send(b'!')
        except OSError:
            pass  # Already woken or shutting down.

    def serve(timeout=None):
        deadline = time.monotonic() + timeout if timeout else None
        while status == 1:
            remaining = max(0, deadline - time.monotonic()) if deadline else None
            ready, _, _ = select([server, reader], [], [], remaining)
            if not ready:
                return
            if reader in ready:
                reader.recv(1)
                return
            server.handle_request()

    def interrupt(sig, _):
        nonlocal status
        status = 128 + sig
        wake()

    def monitor(name, proc):
        if name not in PLATFORMS:
            if name == 'browser' and timings is not None:
                with proc.stdout:
                    for line in proc.stdout:
                        if line.strip() == f'[{platforms[0]}] OK  First frame':
                            mark('frame')
                        elif line.strip() == f'[{platforms[0]}] OK  First press':
                            mark('press')
                        print(line, end='', file=sys.stderr)
            proc.wait()
            wake()
            return
        tail = deque(maxlen=25)
        for line in proc.stdout:
            line = line.strip()
            match = ENDPOINT.fullmatch(line)
            if match and 0 < int(match[1]) <= 65535:
                mark('ready')
                server.sessions[name] = 'ws' + line[4:] + 'live'
                print(f'[{name}] Ready', file=sys.stderr)
            elif line.startswith('Stories ['):
                try:
                    server.stories[name] = manifest(line.partition(' ')[2])
                except (ValueError, KeyError, TypeError) as error:
                    print(f'[{name}] Ignoring the story list: {error!r}', file=sys.stderr)
            elif line:
                if line == 'Host ready':
                    mark('host')
                elif line == 'Boot starting':
                    mark('boot_start')
                elif line == 'Boot complete':
                    mark('boot_end')
                elif line == 'Fixture already booted':
                    mark('hot')
                elif line.startswith('BUILD SUCCESSFUL'):
                    mark('built')
                elif line == 'Fixture installed':
                    mark('installed')
                elif line == 'Fixture container located':
                    mark('container')
                elif line == 'Fixture reused':
                    mark('reused')
                elif line == 'Fixture launched':
                    mark('launched')
                line = ENDPOINT.sub('<session>', line)
                if smoke:
                    tail.append(line)
                if not smoke or line.startswith(('Booted ', 'simctl ', 'Fixture reused', 'Fixture installed')):
                    print(f'[{name}]', line, file=sys.stderr)
        proc.stdout.close()
        code = proc.wait()
        server.sessions[name] = False
        if not smoke or code not in (143, -signal.SIGTERM):
            for line in tail:
                print(f'[{name}]', line, file=sys.stderr)
            print(f'[{name}] Exited ({code})', file=sys.stderr)
        if not smoke and all(value is False for value in server.sessions.values()):
            wake()

    children = []

    def track(name, child):
        reader_thread = threading.Thread(target=monitor, args=(name, child), daemon=True)
        children.append((child, reader_thread))
        reader_thread.start()

    def step(name, args, timeout, stdin=None):
        # Serve discovery while the build or browser runs. The signal handler
        # wakes the same wait, including when a child produces no output.
        if status != 1:
            return False
        try:
            capture = name == 'browser' and timings is not None
            proc = subprocess.Popen(args, cwd=HERE.parent, env=env, stdin=stdin,
                                    stdout=subprocess.PIPE if capture else sys.stderr,
                                    text=capture, errors='replace' if capture else None,
                                    start_new_session=True)
        except OSError as e:
            print(f'[{name}] {e}', file=sys.stderr)
            return False
        track(name, proc)
        serve(timeout)
        if status != 1:
            return False
        if proc.returncode is None:
            print(f'[{name}] Timed out after {timeout}s', file=sys.stderr)
        elif proc.returncode:
            print(f'[{name}] Failed ({proc.returncode})', file=sys.stderr)
        return proc.returncode == 0

    previous = {s: signal.signal(s, interrupt) for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)}
    try:
        url = env['WHIT_VIEWER_ORIGIN'] + server.prefix
        if smoke:
            # Install the driver once for all trials of a single comparison.
            driver = Path(env['WHIT_STORIES_POOL']) if timings is not None else work
            if not (driver/'node_modules/playwright-core/package.json').is_file():
                print('[smoke] Preparing Playwright in a temporary directory', flush=True)
                if not step('npm', ['npm', 'install', '--prefix', driver, '--no-save', '--no-audit',
                                    '--no-fund', '--ignore-scripts', 'playwright-core@1.57.0'], 120):
                    return status
            env['WHIT_STORIES_SMOKE'] = '1'
        else:
            print(url, flush=True)
        if build:
            # Reuse Cargo build products across launches.
            target = HERE / 'bridge/target'
            args = ['cargo', 'build', '--locked', '--release', '--target-dir', target,
                    '--manifest-path', HERE / 'bridge/Cargo.toml']
            if not step('cargo', args, 300 if smoke else None):
                return status
            env['WHIT_BRIDGE'] = str(target / 'release/whit-stories-bridge')
        if apksim:
            # Build outside the device timer, even when WHIT_BRIDGE was supplied.
            if not step('gradle', [sys.executable, HERE/'android/fixture.py'], 600 if smoke else None):
                server.sessions['android'] = False
                del commands['android']
                if not commands or status != 1:
                    return status
        started = time.monotonic()
        for name, cmd in commands.items():
            if status != 1:
                break
            try:
                child = subprocess.Popen(cmd, cwd=HERE.parent, env=env, start_new_session=True,
                                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                         text=True, errors='replace')
            except OSError as e:
                print(f'[{name}] {e}', file=sys.stderr)
                server.sessions[name] = False
                continue
            track(name, child)
        if smoke:
            mode = 'both' if len(platforms) == 2 else platforms[0]
            screens = env.get('WHIT_STORIES_SCREENS') or work / 'screens'
            # The session URL is a capability. Keep it out of logs and argv.
            with tempfile.TemporaryFile() as address:
                address.write(url.encode())
                address.seek(0)
                args = ['node', HERE / 'smoke.mjs', driver, screens, '-', mode]
                if step('browser', args, 1080, address) and all(server.sessions[p] for p in platforms):
                    status = 0
        elif not all(value is False for value in server.sessions.values()):
            serve()
    finally:
        for child, _ in children:
            if child.poll() is None:
                stop_group(child, signal.SIGTERM)
        for child, thread in children:
            try:
                child.wait(timeout=100 if timings is not None or reuse_ios else 45)
            except subprocess.TimeoutExpired:
                print('Timed out waiting for launcher cleanup', file=sys.stderr)
                if status == 0:
                    status = 1
                stop_group(child, signal.SIGKILL)
                child.wait()
            thread.join(timeout=1)
        for sig, handler in previous.items():
            signal.signal(sig, handler)
        reader.close()
        writer.close()
    return status


def cleaned(work, name):
    # A terminated launcher alone doesn't establish that its device is gone.
    try:
        data = json.loads((work / name / 'cleanup.json').read_text())
    except (OSError, ValueError):
        data = None
    ok = isinstance(data, dict) and data.get('ok') is True
    label = 'Fixture cleanup' if isinstance(data, dict) and data.get('retained') else 'Temporary device cleanup'
    print(f"[{name}] {'OK' if ok else 'FAIL'}  {label}"
          + ('' if ok else ' could not be verified'), flush=True)
    return ok


def ios_trace(directory, failed, test_redraw):
    guest = directory / 'guest.csv'
    events = guest.read_text(errors='replace').splitlines() if guest.is_file() else []
    host = directory / 'host.log'
    lines = host.read_text(errors='replace').splitlines() if host.is_file() else []
    for line in lines:
        if line.startswith(('Stories redraw ', 'Stories retry move ', 'Stories omitted move ')):
            print('[ios]', line, file=sys.stderr)
    # CI drops one invalidation. Require a redraw of the same point
    # before any further touch. The browser checks the actual crop separately.
    ok = True
    if test_redraw:
        ok = any(a.startswith('S,') and b.startswith('R,') and c.startswith('D,')
                 and a.split(',')[2:] == b.split(',')[2:] == c.split(',')[2:]
                 for a, b, c in zip(events, events[1:], events[2:]))
        print(f"[ios] {'OK' if ok else 'FAIL'}  Redraw after skipped invalidation", flush=True)
        # A separate drag misses a move altogether. Require one retry.
        recovered = ('Stories omitted move id=8' in lines and
                     sum(line.startswith('Stories retry move id=8 ') for line in lines) == 1)
        print(f"[ios] {'OK' if recovered else 'FAIL'}  Retry missing move", flush=True)
        ok &= recovered
    if failed or not ok:
        print('[ios] UIKit events (B/M/E/C = touch, R = redraw request, D = draw):', file=sys.stderr)
        for event in events[-12:]:
            print('[ios]', event, file=sys.stderr)
    return ok


def android_trace(directory):
    # CI recreates the Activity during a drag. The old view must cancel the
    # contact and the new view must take it over at the same point.
    try:
        rows = [line.split(',') for line in (directory / 'contacts.csv').read_text().splitlines()]
    except OSError:
        rows = []
    ok = any(a[1] == 'C' and b[1] == 'R' and a[0] == b[0] and a[2:4] == b[2:4]
             for a, b in zip(rows, rows[1:]))
    print(f"[android] {'OK' if ok else 'FAIL'}  Drag continues after Activity recreation", flush=True)
    return ok


def session(commands, platforms, env, smoke, failed=False, timings=None):
    with tempfile.TemporaryDirectory(prefix='whit-stories-') as tmp:
        work = Path(tmp)
        with LoopbackServer(('127.0.0.1', 0), Viewer) as server:
            server.authority = '127.0.0.1:' + str(server.server_port)
            server.prefix = '/' + secrets.token_hex(16) + '/'
            status = run(server, work, commands, platforms, env, smoke, timings)
        if smoke:
            for name in platforms:
                if (work / name).exists() or not status:
                    failed |= not cleaned(work, name)
            if 'ios' in platforms:
                failed |= not ios_trace(work / 'ios', status, env.get('WHIT_TEST_REDRAW') == '1')
            if 'android' in platforms and env.get('WHIT_TEST_RECREATE') == '1':
                failed |= not android_trace(work / 'android')
            print('[smoke] FAIL' if status or failed else '[smoke] OK', flush=True)
        return status or int(failed)


def main(commands=None, only=None, *, doctor=False, smoke=False, benchmark=False, apksim=True, fresh=False):
    """Tests can supply launcher commands to exercise the viewer without a build."""
    env = environment()
    env['WHIT_STORIES_APKSIM'] = '1' if apksim else '0'
    # Smoke builds contain instrumentation. Keep the user's installed app
    # intact unless a dedicated smoke cache was explicitly requested.
    reuse = not (fresh or benchmark) and (not smoke or bool(env.get('WHIT_STORIES_IOS_CACHE')))
    env['WHIT_STORIES_REUSE_IOS'] = '1' if reuse else '0'
    requested = [only] if only else list(PLATFORMS)
    platforms = (list(commands) if commands is not None else
                 diagnose(env, requested, verbose=doctor, smoke=smoke))
    failed = platforms != requested
    if (doctor and not smoke) or not platforms:
        return int(failed)
    if benchmark:
        from stories_benchmark import compare
        for name in platforms:
            status = compare(name, env, session)
            if status >= 128:
                return status
            failed |= bool(status)
        return int(failed)
    return session(commands, platforms, env, smoke, failed)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(prog=os.environ.get('WHIT_STORIES_COMMAND'), description=__doc__)
    parser.add_argument('command', nargs='?', choices=['doctor', 'clean'],
                        help='check prerequisites (doctor) or remove the stopped Stories iPhone (clean)')
    parser.add_argument('--only', choices=PLATFORMS, help='select one native fixture')
    parser.add_argument('--fresh', action='store_true', help='create and delete a temporary iPhone')
    android = parser.add_mutually_exclusive_group()
    android.add_argument('--emulator', action='store_true',
                         help='use an Android Virtual Device instead of apksim')
    android.add_argument('--apksim', action='store_true',
                         help='use Android CLI apksim (default)')
    parser.add_argument('--smoke', action='store_true',
                        help='also boot, drive the viewer in Chrome and verify cleanup')
    parser.add_argument('--benchmark', action='store_true',
                        help='measure startup with --smoke, one platform at a time')
    args = parser.parse_args()
    if args.command == 'clean':
        if args.only == 'android' or args.smoke or args.benchmark or args.apksim or args.emulator or args.fresh:
            parser.error('clean only accepts --only ios')
        sys.exit(subprocess.call([sys.executable, HERE/'ios/ios_cache.py', 'clean']))
    if args.fresh and (args.only == 'android' or args.benchmark or (args.command and not args.smoke)):
        parser.error('--fresh requires an iOS viewer or smoke run outside a benchmark')
    if (args.apksim or args.emulator) and args.only == 'ios':
        parser.error('Android runtime flags require Android')
    if args.smoke and not args.command:
        parser.error('--smoke requires doctor')
    if args.benchmark and not args.smoke:
        parser.error('--benchmark requires doctor --smoke')
    sys.exit(main(only=args.only, doctor=bool(args.command), smoke=args.smoke, benchmark=args.benchmark,
                  apksim=not args.emulator, fresh=args.fresh))
