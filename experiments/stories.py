"""Run both native Stories fixtures behind a private, loopback-only viewer."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
from select import select
import signal
from socket import socketpair
import subprocess
import sys
import tempfile
import threading

HERE = Path(__file__).resolve().parent
WEB = HERE / 'ios-device'
PLATFORMS = ('ios', 'android')
ENDPOINT = re.compile(r'http://127\.0\.0\.1:([0-9]{1,5})/[0-9a-f]{32}/')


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
            body = b'const baseline = false;\n' + (WEB / 'app.js').read_bytes()
        elif path == self.server.prefix + 'sessions':
            kind = 'application/json'
            body = json.dumps(self.server.sessions.copy()).encode()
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


def run(server, work, commands, only):
    env = os.environ.copy()
    for name in ('WHIT_BASELINE', 'WHIT_WATCH', 'WHIT_TEST_STALE', 'WHIT_COMPARE',
                 'WHIT_RUNS', 'WHIT_INTERRUPT_TEST', 'WHIT_RESET_FIFO'):
        env.pop(name, None)
    sdk = Path.home() / 'Library/Android/sdk'
    if sys.platform == 'darwin' and sdk.is_dir() and not env.get('ANDROID_SDK_ROOT'):
        env.setdefault('ANDROID_HOME', str(sdk))
    env.update(BACKEND='browser', WHIT_MODE='fast', TEST_BROWSER='0',
               WHIT_VIEWER_ORIGIN='http://' + server.authority)
    build = commands is None and not env.get('WHIT_BRIDGE')
    if commands is None:
        commands = {p: ['bash', HERE / (p + '-device/run.sh'), work / p]
                    for p in PLATFORMS if not only or p == only}
    if env.get('WHIT_BRIDGE'):
        env['WHIT_BRIDGE'] = str(Path(env['WHIT_BRIDGE']).resolve())

    server.sessions = {p: None if p in commands else False for p in PLATFORMS}
    # Sleep until actual HTTP traffic, a process exit or a stop signal. In
    # particular, there is no periodic work while both previews are idle.
    reader, writer = socketpair()
    writer.setblocking(False)
    server.timeout = 0
    status = 1

    def wake():
        try:
            writer.send(b'!')
        except OSError:
            pass  # Already woken or shutting down.

    def serve():
        while status == 1:
            ready, _, _ = select([server, reader], [], [])
            if reader in ready:
                reader.recv(1)
                return
            server.handle_request()

    def interrupt(sig, _):
        nonlocal status
        status = 128 + sig
        wake()

    def monitor(name, proc):
        if name == 'cargo':
            proc.wait()
            wake()
            return
        for line in proc.stdout:
            line = line.strip()
            match = ENDPOINT.fullmatch(line)
            if match and 0 < int(match[1]) <= 65535:
                server.sessions[name] = 'ws' + line[4:] + 'live'
                print(f'[{name}] Ready', file=sys.stderr)
            elif line:
                print(f'[{name}]', ENDPOINT.sub('<session>', line), file=sys.stderr)
        code = proc.wait()
        server.sessions[name] = False
        print(f'[{name}] Exited ({code})', file=sys.stderr)
        if all(value is False for value in server.sessions.values()):
            wake()

    children = []

    def track(name, child):
        reader_thread = threading.Thread(target=monitor, args=(name, child), daemon=True)
        children.append((child, reader_thread))
        reader_thread.start()

    previous = {s: signal.signal(s, interrupt) for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)}
    try:
        print(env['WHIT_VIEWER_ORIGIN'] + server.prefix, flush=True)
        if build:
            # Reuse Cargo build products across launches. Device state stays disposable.
            target = WEB / 'bridge' / 'target'
            env['WHIT_BRIDGE'] = str(target / 'release/whit-ios-probe')
            args = ['cargo', 'build', '--locked', '--release', '--target-dir', target,
                    '--manifest-path', WEB / 'bridge/Cargo.toml']
            try:
                cargo = subprocess.Popen(args, cwd=HERE.parent, stdout=sys.stderr, start_new_session=True)
            except OSError as e:
                print(f'[cargo] {e}', file=sys.stderr)
                return status
            track('cargo', cargo)
            serve()
            if status != 1 or cargo.returncode:
                return status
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
        if not all(value is False for value in server.sessions.values()):
            serve()
        return status
    finally:
        for child, _ in children:
            if child.poll() is None:
                stop_group(child, signal.SIGTERM)
        for child, thread in children:
            try:
                child.wait(timeout=45)
            except subprocess.TimeoutExpired:
                stop_group(child, signal.SIGKILL)
                child.wait()
            thread.join(timeout=1)
        for sig, handler in previous.items():
            signal.signal(sig, handler)
        reader.close()
        writer.close()


def main(commands=None, only=None):
    """Tests can supply launcher commands to exercise the viewer without a build."""
    with tempfile.TemporaryDirectory(prefix='whit-stories-') as work:
        with ThreadingHTTPServer(('127.0.0.1', 0), Viewer) as server:
            server.authority = '127.0.0.1:' + str(server.server_port)
            server.prefix = '/' + secrets.token_hex(16) + '/'
            return run(server, Path(work), commands, only)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--only', choices=PLATFORMS, help='start just one native fixture')
    sys.exit(main(only=parser.parse_args().only))
