"""Reuse the Stories debug APK while its sources and build inputs match."""
import hashlib
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
APK = HERE/'app/build/outputs/apk/debug/app-debug.apk'


def inputs():
    paths = [HERE/name for name in ('app/build.gradle.kts', 'settings.gradle.kts',
                                     'gradle.properties', 'gradlew')]
    for directory in ('app/src', 'gradle'):
        paths += sorted(p for p in (HERE/directory).rglob('*') if p.is_file())
    digest = hashlib.sha256()
    for path in paths:
        digest.update(path.relative_to(HERE).as_posix().encode() + b'\0')
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def stamp(sources):
    return sources + ' ' + hashlib.sha256(APK.read_bytes()).hexdigest()


def current():
    try:
        return APK.with_suffix('.inputs').read_text() == stamp(inputs())
    except (OSError, UnicodeError):
        return False


def prepare():
    if current():
        return
    before = inputs()
    print('Building the Android Stories APK', flush=True)
    subprocess.run([HERE/'gradlew', ':app:assembleDebug', '--no-daemon'], cwd=HERE, check=True)
    if before != inputs():
        raise RuntimeError('Android inputs changed during the build. Restart Stories.')
    # Publish only a successful build. The adjacent file travels with the APK
    # on CI, so a different checkout time or directory does not force a rebuild.
    value = stamp(before)
    with tempfile.NamedTemporaryFile('w', dir=APK.parent, delete=False) as tmp:
        tmp.write(value)
    Path(tmp.name).replace(APK.with_suffix('.inputs'))


if __name__ == '__main__':
    prepare()
