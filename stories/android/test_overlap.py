"""Test the build gate with real subprocess groups and a fake SDK."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class OverlapTest(unittest.TestCase):
    def exercise(self, trial, result):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ('run.sh', 'emulator.py', 'android_tools.py', 'fixture.py'):
                shutil.copyfile(Path(__file__).with_name(name), root/name)
            (root/'launch.py').write_text("""
from pathlib import Path
assert Path('assembled').exists()
Path('installed').touch()
""")
            def tool(name, script):
                path = root/name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('#!/bin/bash\nset -eu\n'+script+'\n')
                path.chmod(0o755)

            tool('gradlew', """
[[ "$*" == ":app:assembleDebug --no-daemon" ]]
echo $$ > builder
if [[ $WHIT_STORIES_TRIAL == parallel ]]; then
    until [[ -f booting ]]; do sleep .05; done
fi
if [[ $RESULT == failure ]]; then exit 1; fi
if [[ $RESULT == abort ]]; then exec sleep 30; fi
touch assembled
""")
            tool('cmdline-tools/latest/bin/avdmanager', """
if [[ $WHIT_STORIES_TRIAL == cold ]]; then test -f assembled; fi
mkdir -p "${10}"
touch "${10}/config.ini"
echo "$4" > avd-name
""")
            tool('platform-tools/adb', """
case "$*" in
    *sys.boot_completed) echo 1 ;;
    *ro.boot.qemu.avd_name) cat avd-name ;;
esac
""")
            tool('emulator/emulator', """
touch booting
if [[ $RESULT == abort ]]; then exit 1; fi
exec sleep 30
""")
            env = dict(os.environ, ANDROID_HOME=tmp, WHIT_STORIES_TRIAL=trial, WHIT_STORIES_SMOKE='1',
                       WHIT_BRIDGE='unused', WHIT_VIEWER_ORIGIN='unused', WHIT_ANDROID_BOOT_SECONDS='5', RESULT=result)
            proc = subprocess.run(['bash', 'run.sh', 'out'], cwd=tmp, env=env, capture_output=True,
                                  text=True, timeout=15)
            self.assertEqual(proc.returncode == 0, result == 'success', proc.stdout+proc.stderr)
            self.assertEqual((root/'installed').exists(), result == 'success')
            self.assertTrue(json.loads((root/'out/cleanup.json').read_text())['ok'])
            with self.assertRaises(ProcessLookupError):
                os.kill(int((root/'builder').read_text()), 0)

    def test_gate(self):
        self.exercise('cold', 'success')
        for result in ('success', 'failure', 'abort'):
            with self.subTest(result=result):
                self.exercise('parallel', result)
