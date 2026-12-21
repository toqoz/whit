"""Exercise the real Compose pad in a disposable apksim instance without ADB."""
import io
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time

from PIL import Image

CLI = ['android', '--no-metrics', 'apksim', '--']
PROFILE = dict(name='whit', width=1080, height=1920, densityDpi=480, locale='en-US',
               night=False, fontScale=1, refreshRate=60, apiLevel=37, systemBars=False)


def control(root, command):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(4)
        conn.connect(str(root / 'control.sock'))
        conn.sendall(command.encode() + b'\n')
        with conn.makefile('rb') as stream:
            status, length = stream.readline(128).split()
            size = int(length)
            if not 0 <= size <= 16 * 1024 * 1024:
                raise ValueError('Unexpected control response size')
            data = stream.read(size)
            if status != b'OK' or len(data) != size:
                raise RuntimeError(f'{command}: {status!r} {data[:140]!r}')
            return data


def exercise(apk, work):
    instance = 'whit-' + secrets.token_hex(6)
    root = Path.home() / '.apksim/run' / instance
    root.mkdir(mode=0o700, exist_ok=False, parents=True)
    profile = work / 'profile.json'
    profile.write_text(json.dumps(PROFILE))
    files = root / 'data/data/dev.whit.stories/files'
    token = secrets.token_hex(16)
    command = CLI + [str(apk), '--instance', instance, '--profile', str(profile), '--headless',
                     '--activity', 'dev.whit.stories.StoryActivity', '--timeout', '40',
                     '--', '--es', 'session', token]
    log = work / 'app.log'
    began = time.monotonic()
    with log.open('w') as out:
        app = sp.Popen(command, stdout=out, stderr=sp.STDOUT, start_new_session=True)
    timing = {}

    def check(deadline, state):
        if app.poll() is not None:
            raise RuntimeError(f'apksim exited ({app.returncode}) during {state}')
        if time.monotonic() > deadline:
            raise TimeoutError(state)

    def marker(label, x, y, rgb):
        deadline = time.monotonic() + 6
        actual = None
        while True:
            check(deadline, f'{label} at {x},{y} expected {rgb}, got {actual}')
            with Image.open(io.BytesIO(control(root, 'screenshot'))) as image:
                if image.size != (1080, 1920):
                    raise ValueError(image.size)
                actual = image.getpixel((x, y))[:3]
            if max(abs(a-b) for a, b in zip(actual, rgb)) < 6:
                timing[label] = round(time.monotonic()-began, 3)
                return
            time.sleep(.02)

    try:
        while not (files / 'contacts.csv').is_file() or not (root / 'control.sock').is_socket():
            check(began+20, 'Activity startup')
            time.sleep(.02)
        marker('frame', 540, 960, (101, 159, 255))
        for action, x, y in [('down', 300, 816), ('move', 780, 1104), ('up', 780, 1104)]:
            control(root, f'input {action} {x} {y}')
            marker(action, x, y, (255, 146, 92) if action == 'up' else (69, 240, 175))
        contacts = [line.split(',')[1:4] for line in (files / 'contacts.csv').read_text().splitlines()]
        if contacts != [['B','0.25','0.25'], ['M','0.75','0.75'], ['E','0.75','0.75']]:
            raise ValueError(contacts)
        print('[apksim] Verified pixels and contacts', json.dumps(timing), flush=True)
        time.sleep(.7)
        print('bounds', (files/'bounds').is_file())
        if sys.platform == 'darwin':
            proc = sp.run(['lsof', '-n', '-a', '-g', str(app.pid), '-U'], capture_output=True, text=True)
            print('\n'.join(l for l in proc.stdout.splitlines() if 'whit_' in l or instance in l or 'apksim' in l)[:560])
        control(root, 'quit')
        if app.wait(5) != 0:
            raise RuntimeError('apksim failed during exit')
    finally:
        if app.poll() is None:
            os.killpg(app.pid, signal.SIGTERM)
            app.wait(6)
        lines = log.read_text(errors='replace').replace(token, '<session>').splitlines()
        for line in lines:
            if any(s in line for s in ('DROIDSIM-GPU', 'DROIDSIM-WARN gpu', 'renderer=', 'WhitStory:', 'Caused by:', 'DROIDSIM-RUN crash', 'device-props.sh:')):
                print(line[:230])
        if not timing:
            print('\n'.join(s[:220] for s in lines[-6:]))
        import shutil
        shutil.rmtree(root)


if __name__ == '__main__':
    os.environ['ANDROID_CLI_APKSIM'] = '1'
    apk = Path('app-debug.apk').resolve()
    for _ in range(3):
        with tempfile.TemporaryDirectory(prefix='whit-apksim-') as tmp:
            exercise(apk, Path(tmp))
