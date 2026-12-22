"""Connect a single disposable AVD to the viewer over an ADB forward."""
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import subprocess as sp
import sys
import time

PKG = 'dev.whit.stories'
SERIAL = os.environ['WHIT_SERIAL']


def adb(*args, timeout=20):
    return sp.check_output(['adb', '-s', SERIAL, *args], timeout=timeout)


def guest(name):
    return adb('exec-out', 'run-as', PKG, 'cat', 'files/' + name).decode().strip()


def preview(tmp, out, capture):
    token = secrets.token_hex(16)
    print('Starting', capture, 'capture', flush=True)
    adb('shell', 'am', 'force-stop', PKG)
    adb('shell', 'wm', 'dismiss-keyguard')
    adb('shell', 'run-as', PKG, 'rm', '-f', 'files/bounds')
    # CI replaces the Activity once before input and once during a drag.
    recreate = os.environ.get('WHIT_TEST_RECREATE') == '1' and os.environ.get('WHIT_STORIES_SMOKE') == '1'
    forward = bridge = None
    try:
        adb('shell', 'am', 'start', '-W', '-n', PKG+'/.StoryActivity', '--es', 'session', token,
            '--es', 'capture', capture, '--ez', 'recreate', str(recreate).lower(), timeout=60)
        for _ in range(120):
            bounds, _, endpoint = guest('bounds').rpartition(' ')
            if bounds.split()[2:] == ['960', '576'] and re.fullmatch(r'whit_[0-9a-f-]{36}', endpoint):
                break
            time.sleep(.25)
        else:
            raise RuntimeError('No 960x576 Compose view: ' + bounds)
        print('Compose bounds', bounds, flush=True)
        print('Stories', guest('stories.json'), flush=True)
        socket = tmp/('stage-'+secrets.token_hex(4)+'.sock')
        adb('forward', '--no-rebind', 'localfilesystem:'+str(socket), 'localabstract:'+endpoint)
        forward = 'localfilesystem:'+str(socket)
        bridge = sp.Popen([os.environ['WHIT_BRIDGE'], '--android', socket],
                          env=dict(os.environ, WHIT_SOCKET_TOKEN=token), stdout=sp.PIPE, text=True)
        url = bridge.stdout.readline().strip()
        if not url.startswith('http://127.0.0.1:'):
            raise ConnectionError('No initial Android frame')
        print(url, flush=True)
        sys.exit(bridge.wait())
    except Exception:
        window = adb('shell', 'dumpsys', 'window', 'windows').decode(errors='replace')
        for row in window.splitlines():
            if 'mCurrentFocus=' in row or 'mFocusedApp=' in row:
                print(row.replace(token, '<session>'), file=sys.stderr)
        log = adb('logcat', '-d', '-s', 'AndroidRuntime:E', 'WhitStory:I').decode(errors='replace')
        print(log.replace(token, '<session>')[-3000:], file=sys.stderr)
        raise
    finally:
        if bridge is not None:
            bridge.terminate()
            bridge.wait(timeout=4)
        if forward is not None:
            adb('forward', '--remove', forward)
        (out/'contacts.csv').write_text(guest('contacts.csv')+'\n')
        if os.environ.get('GITHUB_ACTIONS') == 'true':
            log = adb('logcat', '-d', '-s', 'WhitStory:I').decode(errors='replace')
            print(log.replace(token, '<session>')[-1800:], flush=True)
            print('Last contacts', (out/'contacts.csv').read_text().splitlines()[-5:], flush=True)


if __name__ == '__main__':
    def stop(signum, _frame):
        raise SystemExit(128+signum)

    signal.signal(signal.SIGTERM, stop)
    tmp = Path(sys.argv[1]).resolve()
    out = Path(os.environ['WHIT_OUT'])
    apk = Path('app/build/outputs/apk/debug/app-debug.apk')
    trial = os.environ.get('WHIT_STORIES_TRIAL')
    if trial in ('seed', 'prepared'):
        saved = Path(os.environ['WHIT_STORIES_POOL'])/'fixture.apk'
        if trial == 'seed':
            shutil.copyfile(apk, saved)
        apk = saved
    adb('install', '-t', str(apk), timeout=120)
    capture = os.environ.get('WHIT_CAPTURE', 'pixel')
    if capture not in ('pixel', 'layer'):
        raise ValueError('Expected WHIT_CAPTURE=pixel or layer')
    try:
        preview(tmp, out, capture)
    except ConnectionError:
        # No user input has been accepted if the bridge never announced a URL.
        print('Android disconnected before the first frame. Restarting the app once.', flush=True)
        preview(tmp, out, capture)
