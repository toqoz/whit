"""Run one command against an exclusively owned, disposable Android AVD."""
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time

import android_tools


stopping = 0


def request_stop(signum, _frame):
    # Never throw between Popen and recording the PID for cleanup.
    global stopping
    stopping = signum


def adb(*args, timeout=10):
    return sp.check_output(['adb', *args], text=True, timeout=timeout, stderr=sp.PIPE).strip()


def devices():
    return {line.split()[0] for line in adb('devices').splitlines()[1:] if line.strip()}


def port_pair():
    taken = devices()
    for port in range(5554, 5682, 2):
        if f'emulator-{port}' in taken:
            continue
        try:
            with socket.socket() as console, socket.socket() as transport:
                console.bind(('127.0.0.1', port))
                transport.bind(('127.0.0.1', port+1))
                return port
        except OSError:
            continue
    raise RuntimeError('No free emulator port pair')


def stop_group(proc):
    # Signal only process groups created by this launcher. Never direct an
    # adb kill at a port another emulator could have claimed in the meantime.
    if proc is None:
        return True
    for sig, seconds in ((signal.SIGTERM, 8), (signal.SIGKILL, 4)):
        try:
            os.killpg(proc.pid, sig)
            until = time.monotonic()+seconds
            confirmed = False
            while time.monotonic() < until:
                proc.poll()
                try:
                    os.killpg(proc.pid, 0)
                    confirmed = True
                except PermissionError:
                    # macOS can deny a probe after accepting SIGTERM. Recheck
                    # until the deadline without assuming the group is gone.
                    confirmed = False
                time.sleep(.1)
            if not confirmed:
                return False
        except PermissionError:
            # A refused signal must not skip the other group's teardown.
            return False
        except ProcessLookupError:
            try:
                proc.wait(timeout=2)
            except sp.TimeoutExpired:
                return False
            return True
    return False


def wait_for_boot(emulator, serial, name, build=None):
    target = ('-s', serial, 'shell')
    deadline = time.monotonic() + int(os.environ.get('WHIT_ANDROID_BOOT_SECONDS', '300'))
    while time.monotonic() < deadline:
        if stopping:
            raise SystemExit(128+stopping)
        if emulator.poll() is not None:
            raise RuntimeError('Emulator quit during boot. See emulator.log')
        if build and build.poll():
            raise RuntimeError('Gradle failed during boot')
        try:
            if adb(*target, 'getprop', 'sys.boot_completed') == '1':
                actual = (adb(*target, 'getprop', 'ro.boot.qemu.avd_name') or
                          adb(*target, 'getprop', 'ro.kernel.qemu.avd_name'))
                if not actual:
                    actual = adb('-s', serial, 'emu', 'avd', 'name').splitlines()[0]
                if actual != name or emulator.poll() is not None:
                    raise RuntimeError('Unexpected AVD identity')
                break
        except sp.SubprocessError:
            pass  # ADB is initially offline.
        time.sleep(1)
    else:
        raise TimeoutError('Emulator failed to boot. See emulator.log')
    for command in ('input keyevent KEYCODE_WAKEUP', 'wm dismiss-keyguard',
                    'settings put system screen_off_timeout 1800000',
                    'wm user-rotation lock 0', 'wm size 1008x1104', 'wm density 480'):
        adb(*target, *command.split(), timeout=30)


def create_avd(manager, tmp, name, image, api):
    home = tmp/'.android'
    avds = home/'avd'
    avds.mkdir(parents=True)
    avd = avds/(name+'.avd')
    manager_env = dict(os.environ, ANDROID_USER_HOME=str(home), ANDROID_SDK_HOME=tmp,
                       ANDROID_AVD_HOME=str(avds), ANDROID_EMULATOR_HOME=str(home))
    sp.run([manager, 'create', 'avd', '-n', name, '-k', image,
            '-d', 'pixel_6', '-p', avd], input='no\n', text=True, check=True,
           env=manager_env, timeout=120)
    if not (avd/'config.ini').is_file():
        raise RuntimeError('Missing AVD configuration')
    # Shrink the virtual display itself, keeping the pad at 960 x 576.
    config = avd/'config.ini'
    geometry = {'hw.lcd.width':'1008', 'hw.lcd.height':'1104', 'hw.lcd.density':'480',
                'skin.name':'1008x1104', 'skin.path':'1008x1104'}
    lines = [line for line in config.read_text().splitlines() if line.partition('=')[0].strip() not in geometry]
    lines.extend(f'{key}={value}' for key,value in geometry.items())
    config.write_text('\n'.join(lines)+'\n')
    (avds/(name+'.ini')).write_text(f'path={avd}\ntarget=android-{api}\n')


def benchmark_dir(trial):
    # Only the smoke driver owns this short-lived pool. Do not adopt a user's AVD.
    pool = Path(os.environ.get('WHIT_STORIES_POOL', ''))
    if (trial not in ('seed', 'warm') or os.environ.get('WHIT_STORIES_SMOKE') != '1'
            or not pool.is_absolute() or pool.is_symlink() or not pool.is_dir()
            or pool.stat().st_uid != os.getuid() or pool.stat().st_mode & 0o077):
        raise RuntimeError('Expected a private Stories benchmark directory')
    tmp = pool/'avd'
    if trial == 'seed':
        tmp.mkdir(mode=0o700)
    elif tmp.is_symlink() or not tmp.is_dir():
        raise RuntimeError('Missing benchmark AVD')
    return tmp


def snapshot(trial, tmp, serial):
    # Android may silently fall back to a cold boot. A restored kernel must
    # have the seed's boot ID, and the snapshot must predate app installation.
    guest = ('-s', serial, 'shell')
    boot = adb(*guest, 'cat', '/proc/sys/kernel/random/boot_id')
    if not re.fullmatch('[0-9a-f-]{36}', boot):
        raise RuntimeError('Missing guest boot ID')
    if trial == 'seed':
        reply = adb('-s', serial, 'emu', 'avd', 'snapshot', 'save', 'whit_ready', timeout=90)
        if 'KO' in reply:
            raise RuntimeError(f'Could not save snapshot: {reply}')
        (tmp/'boot').write_text(boot)
        return 'saved'
    if boot != (tmp/'boot').read_text():
        raise RuntimeError('Snapshot restore fell back to a cold boot')
    if adb(*guest, 'pm', 'list', 'packages', 'dev.whit.stories'):
        raise RuntimeError('Snapshot already contains the Stories fixture')
    return 'restored'


def main(out, command, assemble=None):
    sdk = android_tools.sdk_root(os.environ)
    if not sdk:
        raise RuntimeError('Set ANDROID_HOME to your Android SDK directory')
    manager = android_tools.avdmanager(sdk)
    if not android_tools.executable(manager):
        raise RuntimeError('Install Android SDK command-line tools')
    os.environ['PATH'] = os.pathsep.join([str(sdk/'platform-tools'), str(manager.parent),
                                          str(sdk/'emulator'), os.environ['PATH']])
    api, abi, gpu = android_tools.device(os.environ)
    image = android_tools.system_image(api, abi)
    out.mkdir(parents=True, exist_ok=True)
    name = 'whit_' + secrets.token_hex(8)
    port = port_pair()
    serial = f'emulator-{port}'
    emulator = child = build = None
    trial = os.environ.get('WHIT_STORIES_TRIAL', 'cold')
    if trial == 'prepared':
        trial = 'warm'  # Only the APK source differs.
    workdir = tempfile.TemporaryDirectory(prefix='whit-avd-') if trial in ('cold', 'parallel') else None
    tmp = Path(workdir.name) if workdir else benchmark_dir(trial)
    result = None
    try:
        if assemble:
            build = sp.Popen(assemble, start_new_session=True)
        avds = tmp/'.android'/'avd'
        if trial == 'warm':
            name = (tmp/'name').read_text()
            if not re.fullmatch('whit_[0-9a-f]{16}', name):
                raise RuntimeError('Invalid benchmark AVD name')
        else:
            create_avd(manager, tmp, name, image, api)
            if trial == 'seed':
                (tmp/'name').write_text(name)
        if stopping:
            raise SystemExit(128+stopping)
        # Intel macOS lacks native GLES 3.1. The API 34 control uses the
        # host's GL path without silently substituting Vulkan software.
        extra = ['-no-snapshot'] if workdir else ['-no-snapshot-save']
        if trial == 'warm':
            extra.extend(['-snapshot', 'whit_ready'])
        if gpu == 'host':
            extra.extend(['-accel', 'on', '-cores', '2', '-show-kernel'])
            if api == '34':
                extra.extend(['-feature', '-Vulkan'])
        with (out/'emulator.log').open('w') as log:
            if 'WHIT_STORIES_TRIAL' in os.environ:
                print('Boot starting', flush=True)
            emulator = sp.Popen([sdk/'emulator/emulator', '-avd', name, '-port', str(port),
                                 '-no-window', '-no-audio', '-no-boot-anim',
                                 '-gpu', gpu, '-memory', '2048', *extra],
                                env=dict(os.environ, ANDROID_AVD_HOME=str(avds)),
                                stdout=log, stderr=sp.STDOUT, start_new_session=True)
        try:
            wait_for_boot(emulator, serial, name, build)
            if 'WHIT_STORIES_TRIAL' in os.environ:
                print('Boot complete', flush=True)
        except TimeoutError:
            print('Boot did not finish. Last emulator messages:', flush=True)
            for line in (out/'emulator.log').read_text(errors='replace').splitlines()[-25:]:
                if len(line) < 240 and 'pubkey' not in line:
                    print(line)
            raise
        if stopping:
            raise SystemExit(128+stopping)
        info = adb('-s', serial, 'shell', 'dumpsys', 'SurfaceFlinger', timeout=25)
        renderer = '\n'.join(line.strip() for line in info.splitlines() if 'GLES:' in line)
        (out/'renderer.txt').write_text(renderer+'\n')
        print('Renderer', renderer, flush=True)
        if gpu == 'host' and (not renderer or any(word in renderer.lower() for word in
                ('swiftshader', 'llvmpipe', 'lavapipe', 'software'))):
            raise RuntimeError('No confirmed host renderer. See renderer.txt')
        if not workdir:
            result = snapshot(trial, tmp, serial)
            if stopping:
                raise SystemExit(128+stopping)
        suffix = f' (snapshot {result})' if result else ''
        print('Booted', serial, name, 'PID', str(emulator.pid) + suffix, flush=True)
        if build:
            while build.poll() is None and not stopping:
                if emulator.poll() is not None:
                    raise RuntimeError('Emulator quit during build')
                time.sleep(.1)
            if stopping:
                raise SystemExit(128+stopping)
            if build.returncode:
                raise RuntimeError('Gradle failed before installation')
        env = dict(os.environ, ANDROID_SERIAL=serial, WHIT_SERIAL=serial, WHIT_ABI=abi,
                   WHIT_OUT=str(out), WHIT_EMULATOR_PID=str(emulator.pid))
        child = sp.Popen(command, env=env, start_new_session=True)
        while child.poll() is None and not stopping:
            if emulator.poll() is not None:
                raise RuntimeError('Emulator exited while the command was running')
            time.sleep(.2)
        status = 128+stopping if stopping else child.returncode
    finally:
        # The wrapper may have exited while its workers still hold the pipe.
        build_gone = stop_group(build)
        child_gone = stop_group(child)
        emulator_gone = stop_group(emulator)
        absent = False
        for _ in range(20):
            try:
                absent = serial not in devices()
            except sp.SubprocessError:
                break
            if absent:
                break
            time.sleep(.25)
        cleanup = dict(serial=serial, child_gone=child_gone, emulator_gone=emulator_gone,
                       adb_gone=absent, emulator_pid=emulator.pid if emulator else None)
        if build:
            cleanup['build_gone'] = build_gone
        # Write evidence on failed child runs and interrupted boots too.
        if workdir:
            workdir.cleanup()
        else:
            cleanup['snapshot'] = result
        cleanup['avd_deleted'] = not tmp.exists()
        cleanup['ok'] = (build_gone and child_gone and emulator_gone and absent and
                         (not workdir or cleanup['avd_deleted']))
        (out/'cleanup.json').write_text(json.dumps(cleanup, indent=2)+'\n')
        print('Cleanup', cleanup, flush=True)
    if not cleanup['ok']:
        raise RuntimeError('Incomplete emulator teardown')
    return status if status >= 0 else 128-status


if __name__ == '__main__':
    if '--' not in sys.argv[2:-1]:
        sys.exit('Usage: python3 emulator.py OUTPUT [build command...] -- command [arguments...]')
    split = sys.argv.index('--', 2)
    for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, request_stop)
    sys.exit(main(Path(sys.argv[1]).resolve(), sys.argv[split+1:], sys.argv[2:split]))
