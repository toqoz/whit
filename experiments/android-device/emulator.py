"""Run one command against an exclusively owned, disposable Android AVD."""
import json
import os
from pathlib import Path
import platform
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time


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


def wait_for_boot(emulator, serial, name):
    target = ('-s', serial, 'shell')
    deadline = time.monotonic() + int(os.environ.get('WHIT_ANDROID_BOOT_SECONDS', '300'))
    while time.monotonic() < deadline:
        if stopping:
            raise SystemExit(128+stopping)
        if emulator.poll() is not None:
            raise RuntimeError('Emulator quit during boot. See emulator.log')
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


def main(out, command):
    sdk = Path(os.environ.get('ANDROID_HOME') or os.environ['ANDROID_SDK_ROOT']).resolve()
    tools = sorted(sdk.glob('cmdline-tools/*/bin/avdmanager'))
    manager = sdk/'cmdline-tools/latest/bin/avdmanager'
    if not manager.is_file():
        if not tools:
            raise RuntimeError('Install Android SDK command-line tools')
        manager = tools[-1]
    os.environ['PATH'] = os.pathsep.join([str(sdk/'platform-tools'), str(manager.parent),
                                          str(sdk/'emulator'), os.environ['PATH']])
    api = os.environ.get('WHIT_ANDROID_API', '35')
    if api not in ('34', '35'):
        raise ValueError('Expected WHIT_ANDROID_API=34 or 35')
    gpu = os.environ.get('WHIT_GPU', 'swiftshader')
    if gpu not in ('host', 'swiftshader'):
        raise ValueError('Expected WHIT_GPU=host or swiftshader')
    arch = 'arm64-v8a' if platform.machine() in ('arm64', 'aarch64') else 'x86_64'
    abi = os.environ.get('WHIT_ABI', arch)
    if abi not in ('arm64-v8a', 'x86_64'):
        raise ValueError('Expected WHIT_ABI=arm64-v8a or x86_64')
    out.mkdir(parents=True, exist_ok=True)
    name = 'whit_' + secrets.token_hex(8)
    port = port_pair()
    serial = f'emulator-{port}'
    emulator = child = None
    workdir = tempfile.TemporaryDirectory(prefix='whit-avd-')
    tmp = Path(workdir.name)
    try:
        home = tmp/'.android'
        avds = home/'avd'
        avds.mkdir(parents=True)
        avd = avds/(name+'.avd')
        manager_env = dict(os.environ, ANDROID_USER_HOME=str(home), ANDROID_SDK_HOME=tmp,
                           ANDROID_AVD_HOME=str(avds), ANDROID_EMULATOR_HOME=str(home))
        sp.run([manager, 'create', 'avd', '-n', name, '-k', f'system-images;android-{api};default;{abi}',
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
        if stopping:
            raise SystemExit(128+stopping)
        # Intel macOS lacks native GLES 3.1. The API 34 control uses the
        # host's GL path without silently substituting Vulkan software.
        extra = []
        if gpu == 'host':
            extra.extend(['-accel', 'on', '-cores', '2', '-show-kernel'])
            if api == '34':
                extra.extend(['-feature', '-Vulkan'])
        with (out/'emulator.log').open('w') as log:
            emulator = sp.Popen([sdk/'emulator/emulator', '-avd', name, '-port', str(port),
                                 '-no-window', '-no-audio', '-no-boot-anim', '-no-snapshot',
                                 '-gpu', gpu, '-memory', '2048', *extra],
                                env=dict(os.environ, ANDROID_AVD_HOME=str(avds)),
                                stdout=log, stderr=sp.STDOUT, start_new_session=True)
        try:
            wait_for_boot(emulator, serial, name)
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
        print('Booted', serial, name, 'PID', emulator.pid, flush=True)
        env = dict(os.environ, ANDROID_SERIAL=serial, WHIT_SERIAL=serial, WHIT_ABI=abi,
                   WHIT_OUT=str(out), WHIT_EMULATOR_PID=str(emulator.pid))
        child = sp.Popen(command, env=env, start_new_session=True)
        while child.poll() is None and not stopping:
            if emulator.poll() is not None:
                raise RuntimeError('Emulator exited while the command was running')
            time.sleep(.2)
        status = 128+stopping if stopping else child.returncode
    finally:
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
        # Write evidence on failed child runs and interrupted boots too.
        workdir.cleanup()
        cleanup['avd_deleted'] = not tmp.exists()
        cleanup['ok'] = child_gone and emulator_gone and absent and cleanup['avd_deleted']
        (out/'cleanup.json').write_text(json.dumps(cleanup, indent=2)+'\n')
        print('Cleanup', cleanup, flush=True)
    if not cleanup['ok']:
        raise RuntimeError('Incomplete emulator teardown')
    return status if status >= 0 else 128-status


if __name__ == '__main__':
    if len(sys.argv) < 4 or sys.argv[2] != '--':
        sys.exit('Usage: python3 emulator.py OUTPUT -- command [arguments...]')
    for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, request_stop)
    sys.exit(main(Path(sys.argv[1]).resolve(), sys.argv[3:]))
