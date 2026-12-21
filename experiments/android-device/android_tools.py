"""Resolve the Android tools and image used by both Stories and doctor."""
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import sys
import zipfile


HERE = Path(__file__).resolve().parent
APK = HERE/'app/build/outputs/apk/debug/app-debug.apk'


def executable(path):
    return path.is_file() and os.access(path, os.X_OK)


def sdk_root(env):
    root = env.get('ANDROID_HOME') or env.get('ANDROID_SDK_ROOT')
    return Path(root).resolve() if root else None


def avdmanager(sdk):
    latest = sdk/'cmdline-tools/latest/bin/avdmanager'
    if executable(latest):
        return latest
    tools = (p for p in sdk.glob('cmdline-tools/*/bin/avdmanager') if executable(p))
    return max(tools, key=lambda p: tuple(map(int, re.findall(r'\d+', p.parents[1].name))),
               default=latest)


def device(env):
    arch = 'arm64-v8a' if platform.machine() in ('arm64', 'aarch64') else 'x86_64'
    api = env.get('WHIT_ANDROID_API', '35')
    abi = env.get('WHIT_ABI', arch)
    gpu = env.get('WHIT_GPU', 'swiftshader')
    errors = []
    if api not in ('34', '35'):
        errors.append('WHIT_ANDROID_API=34 or 35')
    if abi not in ('arm64-v8a', 'x86_64'):
        errors.append('WHIT_ABI=arm64-v8a or x86_64')
    if gpu not in ('host', 'swiftshader'):
        errors.append('WHIT_GPU=host or swiftshader')
    if errors:
        raise ValueError('Expected ' + ', '.join(errors))
    return api, abi, gpu


def system_image(api, abi):
    return f'system-images;android-{api};default;{abi}'


def check(env, report):
    from stories_probe import probe

    if env.get('WHIT_STORIES_APKSIM') == '1':
        supported = (sys.platform, platform.machine()) in (('linux', 'x86_64'), ('darwin', 'arm64'))
        report(supported, 'apksim host', 'Use Linux x86_64 or macOS arm64.')
        report(shutil.which('android', path=env.get('PATH')), 'Android CLI on PATH',
               'Install Android CLI and prepare its apksim pack as described in experiments/viewer.md.')
        if sys.platform == 'darwin':
            report(shutil.which('lsof', path=env.get('PATH')), 'lsof', 'Include /usr/sbin on PATH.')
        report(APK.is_file(), 'Prebuilt Android Stories APK',
               'Run experiments/android-device/gradlew -p experiments/android-device :app:assembleDebug')
        return

    # Follow gradlew's JAVA_HOME precedence. Running the wrapper itself can
    # download Gradle and populate a local cache, even for --version.
    java = Path(env['JAVA_HOME'])/'bin/java' if env.get('JAVA_HOME') else 'java'
    settings = probe(env, java, '-XshowSettings:properties', '-version')
    version = re.search(r'(?m)^\s*java\.version = (\d+)(\S*)', settings)
    home = re.search(r'(?m)^\s*java\.home = (.+)$', settings)
    compiler = home and executable(Path(home[1])/'bin/javac')
    label = 'Java ' + (version[1] + version[2] if version else 'unavailable')
    if version and not compiler:
        label += ' (javac missing)'
    report(bool(compiler and version and 17 <= int(version[1]) <= 25), label,
           'Set JAVA_HOME to a JDK 17–25 installation.')

    wrapper = HERE/'gradle/wrapper'
    try:
        props = (wrapper/'gradle-wrapper.properties').read_text()
    except (OSError, UnicodeError):
        props = ''
    valid = (executable(HERE/'gradlew') and zipfile.is_zipfile(wrapper/'gradle-wrapper.jar')
             and re.search(r'(?m)^distributionUrl=.+/gradle-9\.3\.1-bin\.zip$', props))
    report(bool(valid), 'Gradle 9.3.1 wrapper',
           'Restore gradlew and gradle/wrapper in experiments/android-device.')

    try:
        api, abi, _ = device(env)
        image = system_image(api, abi)
    except ValueError as error:
        report(False, 'Emulator settings', str(error))
        image = None
    sdk = sdk_root(env)
    report(bool(sdk and sdk.is_dir()), f'Android SDK {sdk or "unavailable"}',
           'Set ANDROID_HOME to your Android SDK directory.')
    if not sdk or not sdk.is_dir():
        return

    manager = avdmanager(sdk)
    emulator = sdk/'emulator/emulator'
    installer = manager.with_name('sdkmanager')

    def package(name, present, label=None):
        fix = (shlex.join([str(installer), name]) if executable(installer)
               else f'Install {name} in Android Studio SDK Manager.')
        report(present, label or name, fix)

    package('cmdline-tools;latest', executable(manager), 'Command-line tools (avdmanager)')
    package('platform-tools', executable(sdk/'platform-tools/adb'), 'Platform tools (adb)')
    package('platforms;android-36', (sdk/'platforms/android-36/android.jar').is_file())
    package('build-tools;35.0.0', executable(sdk/'build-tools/35.0.0/aapt2'))
    package('emulator', executable(emulator))
    if image:
        package(image, (sdk.joinpath(*image.split(';'))/'system.img').is_file())
    if executable(emulator):
        result = probe(env, emulator, '-accel-check')
        report(bool(re.search(r'(?m)^\s*0\s*$', result)), 'Hardware acceleration',
               'Check access to KVM on Linux or Hypervisor.framework on macOS.')
