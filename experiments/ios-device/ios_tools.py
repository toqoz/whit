"""Read-only probes for the Stories Simulator launcher and doctor."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


DEVICE = 'com.apple.CoreSimulator.SimDeviceType.iPhone-17'


def runtime(items):
    # iPhone 17 requires iOS 26 or newer. Compare version components numerically.
    choices = []
    for item in items:
        ident = item.get('identifier', '')
        match = re.fullmatch(r'com\.apple\.CoreSimulator\.SimRuntime\.iOS-(\d+(?:-\d+)*)', ident)
        if match and item.get('isAvailable'):
            version = tuple(map(int, match[1].split('-')))
            if version >= (26,):
                choices.append((version, ident))
    return max(choices, default=((), ''))[1]


def output(env, *args, timeout=15):
    try:
        return subprocess.check_output(args, env=env, text=True, timeout=timeout,
                                       stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL).strip()
    except subprocess.TimeoutExpired:
        print(f"Timed out after {timeout}s waiting for {' '.join(args)}", file=sys.stderr)
        return ''
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return ''


def listing(env, key):
    # The first simctl call after upgrading Xcode may start a new service.
    timeout = 60 if key == 'runtimes' else 15
    try:
        return json.loads(output(env, 'xcrun', 'simctl', 'list', key, '--json', timeout=timeout))[key]
    except (ValueError, TypeError, KeyError):
        return None


def valid_list(items, key):
    return isinstance(items, list) and all(
        isinstance(item, dict) and isinstance(item.get(key), str) and item[key] for item in items)


def targets(env, key):
    # A cold CoreSimulator service can outlive the first simctl request.
    # A valid empty list is conclusive, even when the required target is missing.
    items = listing(env, key)
    if not valid_list(items, 'identifier'):
        print(f'Retrying simctl list {key}', file=sys.stderr)
        items = listing(env, key)
    return items if valid_list(items, 'identifier') else None


def check(env, report):
    xcode = output(env, 'xcodebuild', '-version').partition('\n')[0]
    report(bool(xcode), xcode or 'Xcode',
           'Install Xcode and select it with DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer')
    report(bool(shutil.which('codesign', path=env.get('PATH'))), 'codesign',
           'Install the macOS command-line tools with xcode-select --install')
    if not xcode:
        return
    report(bool(output(env, 'xcrun', '--find', 'clang')), 'Clang', 'Check xcrun --find clang')
    for sdk in ('macosx', 'iphonesimulator'):
        version = output(env, 'xcrun', '--sdk', sdk, '--show-sdk-version')
        report(bool(version), f'{sdk} SDK {version}'.rstrip(), 'Install the SDK in Xcode Settings → Components')
    runtimes = targets(env, 'runtimes')
    types = targets(env, 'devicetypes') if runtimes is not None else None
    available = types is not None
    report(available, 'CoreSimulator', 'Check xcrun simctl list and finish Xcode first launch')
    if available:
        selected = runtime(runtimes)
        version = selected.rpartition('iOS-')[2].replace('-', '.')
        report(bool(selected), f'iOS runtime {version}'.rstrip(),
               'Install an iOS 26 or newer Simulator runtime in Xcode Settings → Components')
        report(any(item.get('identifier') == DEVICE for item in types),
               'iPhone 17', 'Select an Xcode installation with the iPhone 17 device type')


def confirm_delete(out, udid, deleted):
    devices = listing(os.environ, 'devices')
    absent = isinstance(devices, dict) and all(
        valid_list(group, 'udid') and all(d['udid'].lower() != udid.lower() for d in group)
        for group in devices.values())
    ok = deleted and absent
    (Path(out)/'cleanup.json').write_text(json.dumps(dict(udid=udid, device_absent=absent, ok=ok))+'\n')
    return ok


if __name__ == '__main__':
    if sys.argv[1] == 'select':
        selected = runtime(json.load(sys.stdin)['runtimes'])
        if not selected:
            sys.exit('Install an available iOS 26 or newer Simulator runtime in Xcode')
        print(DEVICE, selected)
    elif sys.argv[1] == 'cleanup':
        if not confirm_delete(sys.argv[2], sys.argv[3], sys.argv[4] == '1'):
            sys.exit('Could not verify removal of the temporary iPhone')
