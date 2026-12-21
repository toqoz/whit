"""Connect a single disposable AVD to the catalog over an ADB forward."""
import csv
import json
import os
from pathlib import Path
import re
import secrets
import signal
import subprocess as sp
import sys
import time

PKG = 'dev.whit.stories'
ROOT = Path(os.environ['WHIT_OUT'])
SERIAL = os.environ['WHIT_SERIAL']


def adb(*args, timeout=20):
    return sp.check_output(['adb', '-s', SERIAL, *args], timeout=timeout)


def guest(name):
    return adb('exec-out', 'run-as', PKG, 'cat', 'files/' + name).decode().strip()


def verify(out, offset, generation):
    trace = json.loads((out/'browser.json').read_text())
    data = '\n'.join(guest('contacts.csv').splitlines()[offset:])
    contacts = list(csv.reader(data.splitlines()))
    (out/'browser-contacts.csv').write_text(data+'\n')
    events = trace['inputs']
    assert len(contacts) == len(events), (len(contacts), len(events))
    for (serial, phase, x, y, _, index), event in zip(contacts, events):
        assert int(serial) == event['id'] and phase == 'BME'[event['phase']], (serial, phase, event)
        assert int(index) == generation
        assert abs(float(x)-event['x']) * 960 < 1.1 and abs(float(y)-event['y']) * 576 < 1.1, (x, y, event)
    print('Matched', len(events), 'browser contacts with Compose', flush=True)


def idle(out):
    def sample():
        # Linux CI. Sum the owned emulator process group only.
        ticks = pages = 0
        for path in Path('/proc').glob('[0-9]*/stat'):
            try:
                fields = path.read_text().rsplit(')', 1)[1].split()
                if fields[2] == os.environ['WHIT_EMULATOR_PID']:
                    ticks += int(fields[11]) + int(fields[12])
                    pages += int(fields[21])
            except (OSError, ValueError):
                pass
        return time.monotonic(), ticks / os.sysconf('SC_CLK_TCK'), pages * os.sysconf('SC_PAGE_SIZE') / 2**20
    start, cpu, _ = sample()
    time.sleep(8)
    end, used, rss = sample()
    assert rss > 0 and used >= cpu
    report = dict(seconds=end-start, cpuPct=100*(used-cpu)/(end-start), rssMiB=rss)
    print('Idle', report, flush=True)
    (out/'idle.json').write_text(json.dumps(report, indent=2)+'\n')


def preview(tmp, out, capture, compare):
    token = secrets.token_hex(16)
    out.mkdir(parents=True, exist_ok=True)
    print('Starting', capture, 'in', out, flush=True)
    adb('shell', 'am', 'force-stop', PKG)
    adb('shell', 'wm', 'dismiss-keyguard')
    adb('shell', 'run-as', PKG, 'rm', '-f', 'files/bounds')
    forward = bridge = None
    try:
        testing = os.environ.get('TEST_BROWSER') == '1'
        adb('shell', 'am', 'start', '-W', '-n', PKG+'/.StoryActivity', '--es', 'session', token,
            '--es', 'capture', capture, '--ez', 'recreate', 'true' if testing else 'false', timeout=60)
        for _ in range(120):
            bounds, _, endpoint = guest('bounds').rpartition(' ')
            if bounds.split()[2:] == ['960', '576'] and re.fullmatch(r'whit_[0-9a-f-]{36}', endpoint):
                break
            time.sleep(.25)
        else:
            raise RuntimeError('No 960x576 Compose view: ' + bounds)
        print('Compose bounds', bounds, flush=True)
        socket = tmp/('pad-'+secrets.token_hex(4)+'.sock')
        adb('forward', '--no-rebind', 'localfilesystem:'+str(socket), 'localabstract:'+endpoint)
        forward = 'localfilesystem:'+str(socket)
        binary = os.environ.get('WHIT_BRIDGE') or tmp/'target/release/whit-ios-probe'
        bridge = sp.Popen([binary, '--android', socket],
                          env=dict(os.environ, WHIT_SOCKET_TOKEN=token), stdout=sp.PIPE, text=True)
        url = bridge.stdout.readline().strip()
        if not url.startswith('http://127.0.0.1:'):
            raise ConnectionError('No initial Android frame')
        (tmp/'url').write_text(url)
        if testing:
            sp.run(['node', '../ios-device/browser-test.mjs', tmp, out], timeout=180, check=True)
            verify(out, 0, 0)
            # Activity recreation can shift the pad after the bridge connects.
            # Use the new screen coordinates for the OS swipe and reference crop.
            current, _, owner = guest('bounds').rpartition(' ')
            if owner != endpoint or current.split()[2:] != ['960', '576']:
                raise RuntimeError('Lost the original Compose session: ' + current)
            (out/'bounds').write_text(current+'\n')
            sp.run(['node', 'session.mjs', tmp, out], timeout=120, check=True)
            rows = list(csv.reader(guest('contacts.csv').splitlines()))
            assert [row[1] + row[5] for row in rows[-30:]] == [
                phase+str(i) for i in range(1, 11) for phase in 'BME']
            if sys.platform == 'linux':
                idle(out)
            (out/'guest-memory.txt').write_bytes(adb('shell', 'dumpsys', 'meminfo', PKG))
            if compare:
                return
            warm = out/'warm'
            warm.mkdir()
            time.sleep(30)
            if sys.platform == 'linux':
                idle(warm)
            (warm/'guest-memory.txt').write_bytes(adb('shell', 'dumpsys', 'meminfo', PKG))
            sp.run(['node', '../ios-device/browser-test.mjs', tmp, warm], timeout=180, check=True)
            verify(warm, len(rows), 11)
        else:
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


def run_preview(tmp, out, capture, compare):
    # No user input has been accepted if the bridge never announced a URL.
    # Retain the first attempt's diagnostics. Never retry a failed gesture.
    try:
        preview(tmp, out, capture, compare)
    except ConnectionError:
        print("Android disconnected before the first frame. Restarting the fixture once.", flush=True)
        (out/'startup-retry').write_text('No first frame on initial connection\n')
        preview(tmp, out, capture, compare)


if __name__ == '__main__':
    def stop(signum, _frame):
        raise SystemExit(128+signum)

    signal.signal(signal.SIGTERM, stop)
    tmp = Path(sys.argv[1]).resolve()
    adb('install', '-t', 'app/build/outputs/apk/debug/app-debug.apk', timeout=120)
    if os.environ.get('WHIT_COMPARE') == '1' and os.environ.get('TEST_BROWSER') == '1':
        # Reuse the AVD and APK. Restart only the fixture between trials.
        for i, capture in enumerate(('pixel', 'layer', 'layer', 'pixel'), 1):
            run_preview(tmp, ROOT/f'{i}-{capture}', capture, True)
    else:
        capture = os.environ.get('WHIT_CAPTURE', 'pixel')
        if capture not in ('pixel', 'layer'):
            raise ValueError('Expected WHIT_CAPTURE=pixel or layer')
        run_preview(tmp, ROOT, capture, False)
