"""Read-only checks for the same tools that start the native Stories previews."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
PLATFORMS = ('ios', 'android')


def probe(env, *args, timeout=15):
    try:
        result = subprocess.run(args, env=env, cwd=HERE.parent, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                text=True, errors='replace', timeout=timeout)
        return result.stdout.strip() if result.returncode == 0 else ''
    except (OSError, subprocess.TimeoutExpired):
        return ''


def environment():
    env = os.environ.copy()
    for name in ('WHIT_BASELINE', 'WHIT_WATCH', 'WHIT_TEST_STALE', 'WHIT_COMPARE',
                 'WHIT_RUNS', 'WHIT_INTERRUPT_TEST', 'WHIT_RESET_FIFO', 'WHIT_STORIES_SMOKE',
                 'WHIT_STORIES_TRIAL', 'WHIT_STORIES_POOL', 'WHIT_STORIES_KEEP_APP'):
        env.pop(name, None)
    sdk = env.get('ANDROID_HOME') or env.get('ANDROID_SDK_ROOT')
    if not sdk and sys.platform == 'darwin':
        default = Path.home() / 'Library/Android/sdk'
        if default.is_dir():
            sdk = default
    if sdk:
        env['ANDROID_HOME'] = str(Path(sdk).resolve())
    if env.get('WHIT_BRIDGE'):
        env['WHIT_BRIDGE'] = str(Path(env['WHIT_BRIDGE']).resolve())
    return env


def browser_tools(env, report):
    node = probe(env, 'node', '--version')
    match = re.fullmatch(r'v(\d+)\.\d+\.\d+', node)
    report(bool(match and int(match[1]) >= 22), 'Node ' + (node if match else 'missing'),
           'Install Node.js 22+ with npm for --smoke.')
    report(bool(shutil.which('npm', path=env.get('PATH'))), 'npm',
           'Install npm for the temporary Playwright driver.')
    chrome = env.get('CHROMIUM_PATH')
    if not chrome:
        mac = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
        chrome = next((path for name in (mac, 'google-chrome', 'chromium', 'chromium-browser')
                       if (path := shutil.which(name, path=env.get('PATH')))), None)
    if chrome:
        env['CHROMIUM_PATH'] = str(Path(chrome).resolve())
    report(chrome and Path(chrome).is_file() and os.access(chrome, os.X_OK),
           'Chrome / Chromium' + (f' ({chrome})' if chrome else ''),
           'Install Chrome or set CHROMIUM_PATH to the browser executable.')


def diagnose(env, platforms, *, verbose, smoke):
    """Report all failures, returning only the sides we can actually start."""
    failed = set()

    def report(ok, label, fix=''):
        if not ok:
            failed.add(group)
        if verbose or not ok:
            print(f"[{group}] {'OK' if ok else 'FAIL'}  {label}",
                  file=sys.stdout if verbose else sys.stderr, flush=True)
        if not ok and fix:
            print(f'  Fix: {fix}', file=sys.stdout if verbose else sys.stderr, flush=True)

    group = 'shared'
    report(sys.version_info >= (3, 9), 'Python ' + sys.version.split()[0], 'Use Python 3.9+.')
    report(bool(shutil.which('bash', path=env.get('PATH'))), 'bash', 'Install Bash on PATH.')
    if env.get('WHIT_BRIDGE'):
        bridge = Path(env['WHIT_BRIDGE'])
        report(bridge.is_file() and os.access(bridge, os.X_OK), f'Bridge {bridge}',
               'Fix WHIT_BRIDGE or unset it to build with Cargo.')
    else:
        for tool in ('cargo', 'rustc'):
            command = env.get('RUSTC', 'rustc') if tool == 'rustc' else tool
            version = probe(env, command, '--version')
            match = re.search(r'(?m)^' + tool + r' (\d+)\.(\d+)\.\d+', version)
            report(match and tuple(map(int, match.groups())) >= (1, 85),
                   match[0] if match else f'{tool} missing',
                   'Install a stable Rust toolchain with Rust 2024 support (1.85+).')
    if smoke:
        browser_tools(env, report)

    for group in platforms:
        if group == 'ios' and sys.platform != 'darwin':
            report(False, 'iOS requires macOS', 'Use a Mac or pass --only android.')
            continue
        if group == 'android':
            if env.get('WHIT_STORIES_APKSIM') == '1':
                import platform
                supported = (sys.platform, platform.machine()) in (('linux', 'x86_64'), ('darwin', 'arm64'))
                report(supported, 'apksim host', 'Use Linux x86_64 or macOS arm64.')
                for name in (['android', 'lsof'] if sys.platform == 'darwin' else ['android']):
                    report(shutil.which(name, path=env.get('PATH')), name, 'Install Android CLI and lsof.')
                report((HERE/'android-device/app/build/outputs/apk/debug/app-debug.apk').is_file(),
                       'Prebuilt Android Stories APK',
                       'Run experiments/android-device/gradlew -p experiments/android-device :app:assembleDebug')
                continue
            # environment() has promoted the legacy fallback to ANDROID_HOME.
            # Gradle compares path strings even for a symlink and its target.
            legacy = env.pop('ANDROID_SDK_ROOT', None)
            if legacy and str(Path(legacy).resolve()) != env['ANDROID_HOME']:
                report(False, f"ANDROID_HOME={env['ANDROID_HOME']} conflicts with ANDROID_SDK_ROOT={legacy}",
                       'Set ANDROID_HOME to the intended SDK and unset ANDROID_SDK_ROOT.')
        sys.path.insert(0, str(HERE / (group + '-device')))
        try:
            if group == 'ios':
                import ios_tools as tools
            else:
                import android_tools as tools
        finally:
            sys.path.pop(0)
        tools.check(env, report)
    return [p for p in platforms if 'shared' not in failed and p not in failed]
