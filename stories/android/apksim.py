"""Connect one private, headless apksim process to the existing Stories bridge."""
import json
import os
from pathlib import Path
import re
import secrets
import signal
import stat
import subprocess as sp
import sys
import tempfile
import time

import emulator
from fixture import APK

PROFILE = dict(name='whit', width=1080, height=1920, densityDpi=480, locale='en-US',
               night=False, fontScale=1.0, refreshRate=60, apiLevel=37, systemBars=False)


def mac_socket(table, root):
    # apksim maps Android abstract sockets to private names on macOS. Only
    # the process that owns this instance's control socket can be our app.
    paths = {}
    pid = None
    for row in table.splitlines():
        if row.startswith('p'):
            pid = int(row[1:])
            paths[pid] = []
        elif pid is not None and row.startswith('n'):
            paths[pid].append(row[1:])
    matches = [path for pid, names in paths.items() if str(root/'control.sock') in names
               for path in names if re.fullmatch(rf'/tmp/ds-abs-{pid}-[0-9a-f]+\.sock', path)]
    if len(matches) != 1:
        raise RuntimeError('Expected exactly one app socket for this apksim process')
    return matches[0]


def endpoint(proc, root):
    bounds = root/'data/data/dev.whit.stories/files/bounds'
    # Allow the CLI to fetch its pack on first use.
    deadline = time.monotonic() + 180
    while not bounds.is_file():
        if emulator.stopping:
            raise SystemExit(128 + emulator.stopping)
        if proc.poll() is not None:
            raise RuntimeError(f'apksim exited ({proc.returncode}) before the first commit')
        if time.monotonic() >= deadline:
            raise TimeoutError('No committed Compose view. Check the apksim renderer and EGL.')
        time.sleep(.025)
    geometry, _, name = bounds.read_text().rpartition(' ')
    if geometry != '60 672 960 576' or not re.fullmatch(r'whit_[0-9a-f-]{36}', name):
        raise RuntimeError('Unexpected Compose bounds or endpoint')
    if sys.platform == 'linux':
        return '@' + name
    table = sp.check_output(['lsof', '-n', '-a', '-g', str(proc.pid), '-U', '-Fpn'],
                            text=True, timeout=5)
    return mac_socket(table, root)


def remove_socket(path, identity):
    # macOS maps an abstract socket outside the instance directory. Never
    # delete another process's replacement or follow a symlink.
    try:
        current = path.lstat()
        if not os.path.samestat(identity, current):
            return False
        path.unlink()
    except FileNotFoundError:
        pass
    return True


def launch(out, root, cleanup):
    token = secrets.token_hex(16)
    profile = out/'profile.json'
    profile.write_text(json.dumps(PROFILE))
    capture = os.environ.get('WHIT_CAPTURE', 'layer')
    if capture not in ('layer', 'pixel'):
        raise ValueError('Expected WHIT_CAPTURE=layer or pixel')
    command = ['android', '--no-metrics', 'apksim', '--', str(APK),
               '--instance', root.name, '--profile', str(profile), '--headless', '--no-webview',
               '--renderer', 'gpu',
               '--activity', 'dev.whit.stories.StoryActivity',
               '--', '--es', 'session', token, '--es', 'capture', capture,
               '--ez', 'portableColors', 'true']
    log = out/'app.log'
    app = bridge = socket_file = None
    try:
        print('Boot starting', flush=True)
        with log.open('w') as stream:
            app = sp.Popen(command, env=dict(os.environ, ANDROID_CLI_APKSIM='1'),
                           stdout=stream, stderr=sp.STDOUT, start_new_session=True)
        path = endpoint(app, root)
        if sys.platform == 'darwin':
            identity = Path(path).lstat()
            if identity.st_uid != os.getuid() or not stat.S_ISSOCK(identity.st_mode):
                raise RuntimeError('Expected an owned socket')
            socket_file = Path(path)
        print('Boot complete', flush=True)
        print('Booted apksim', root.name, flush=True)
        print('Stories', (root/'data/data/dev.whit.stories/files/stories.json').read_text(), flush=True)
        bridge = sp.Popen([os.environ['WHIT_BRIDGE'], '--android', path],
                          env=dict(os.environ, WHIT_SOCKET_TOKEN=token), start_new_session=True)
        while not emulator.stopping and app.poll() is None and bridge.poll() is None:
            time.sleep(.2)
        if not emulator.stopping:
            raise RuntimeError(f'apksim ended early: app={app.poll()}, bridge={bridge.poll()}')
        return 128 + emulator.stopping
    finally:
        bridge_gone = emulator.stop_group(bridge)
        if app and app.poll() is None:
            try:
                app.wait(timeout=2)
            except sp.TimeoutExpired:
                pass
        app_gone = emulator.stop_group(app)
        socket_gone = not socket_file or (app_gone and remove_socket(socket_file, identity))
        cleanup.update(bridge_gone=bridge_gone, app_gone=app_gone, socket_gone=socket_gone)
        if log.is_file():
            lines = log.read_text(errors='replace').splitlines()
            if not emulator.stopping:
                for line in lines[-6:]:
                    print('apksim:', line.replace(token, '<session>')[:230], flush=True)
            for line in lines:
                if any(s in line for s in ('DROIDSIM-RUN renderer=', 'WhitStory:', 'Caused by:',
                                           'DROIDSIM-RUN crash', 'device-props.sh:')):
                    print(line.replace(token, '<session>')[:230], flush=True)
        if not bridge_gone or not app_gone or not socket_gone:
            raise RuntimeError('Could not confirm apksim cleanup')


def main(out):
    out.mkdir(parents=True, exist_ok=True)
    for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, emulator.request_stop)
    parent = Path.home()/'.apksim/run'
    parent.mkdir(parents=True, exist_ok=True)
    cleanup = {}
    directory = tempfile.TemporaryDirectory(prefix='whit-', dir=parent)
    root = Path(directory.name)
    try:
        with directory:
            return launch(out, root, cleanup)
    finally:
        cleanup['instance_deleted'] = not root.exists()
        cleanup['ok'] = 'app_gone' in cleanup and all(cleanup.values())
        (out/'cleanup.json').write_text(json.dumps(cleanup))


if __name__ == '__main__':
    sys.exit(main(Path(sys.argv[1]).resolve()))
