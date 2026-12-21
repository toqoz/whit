"""Exercise the real doctor CLI without downloading tools or starting a device."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import stories
import stories_probe


class DoctorTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = dict(PATH=str(self.root), TEST=str(self.root), WHIT_BRIDGE=sys.executable,
                        CHROMIUM_PATH=sys.executable, ANDROID_HOME=str(self.root/'sdk'),
                        JAVA_HOME=str(self.root/'jdk'), WHIT_ABI='x86_64')
        for name in ('sdk/platform-tools/adb', 'sdk/cmdline-tools/latest/bin/avdmanager',
                     'sdk/platforms/android-36/android.jar', 'sdk/build-tools/35.0.0/aapt2',
                     'sdk/system-images/android-35/default/x86_64/system.img', 'jdk/bin/javac'):
            self.tool(name, 'exit 1')
        self.tool('jdk/bin/java', 'echo "java.home = $JAVA_HOME"; echo "java.version = 25.0.5.1"')
        self.tool('sdk/emulator/emulator', '[ "$1" = -accel-check ] && echo 0')
        self.tool('bash', 'echo unexpected-launch > "$TEST/started"; exit 2')

    def tool(self, name, script):
        path = self.root/name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('#!/bin/sh\n' + script + '\n')
        path.chmod(0o755)

    def cli(self, *args):
        return subprocess.run([sys.executable, stories.__file__, *args], env=self.env,
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              timeout=15)

    def test_only_is_offline_and_never_launches(self):
        result = self.cli('doctor', '--only', 'android')
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn('25.0.5.1', result.stdout)
        self.assertNotIn('[ios]', result.stdout)
        self.assertNotIn('npm', result.stdout)
        self.assertFalse((self.root/'started').exists())
        self.assertEqual(self.cli('--smoke').returncode, 2)

    def test_all_missing_tools_reported_before_smoke(self):
        self.env.update(WHIT_BRIDGE='/missing', JAVA_HOME='/missing',
                        ANDROID_HOME='/missing', CHROMIUM_PATH='/missing')
        result = self.cli('doctor', '--smoke', '--only', 'android')
        self.assertEqual(result.returncode, 1)
        for name in ('WHIT_BRIDGE', 'JAVA_HOME', 'ANDROID_HOME', 'Node', 'npm', 'CHROMIUM_PATH'):
            self.assertIn(name, result.stdout)
        self.assertFalse((self.root/'started').exists())

    def test_partial_readiness_keeps_healthy_side_and_fails_overall(self):
        with patch('stories.diagnose', return_value=['android']), patch('stories.cleaned', return_value=True), \
             patch('stories.run', return_value=0) as run, patch('stories.print'):
            self.assertEqual(stories.main(doctor=True, smoke=True), 1)
            self.assertEqual(run.call_args.args[3], ['android'])

    def test_sdk_default_matches_the_launcher(self):
        with patch.dict(os.environ, {}, clear=True), patch('sys.platform', 'darwin'), \
             patch('stories_probe.Path.home', return_value=self.root):
            sdk = self.root/'Library/Android/sdk'
            sdk.mkdir(parents=True)
            self.assertEqual(stories_probe.environment()['ANDROID_HOME'], str(sdk.resolve()))
            os.environ['ANDROID_SDK_ROOT'] = str(self.root/'custom')
            self.assertEqual(stories_probe.environment()['ANDROID_HOME'], str((self.root/'custom').resolve()))

    def test_smoke_requires_driver_and_teardown(self):
        self.tool('npm', 'exit 0')
        self.tool('node', '''
if [ "$1" = --version ]; then echo v22.0.0; exit; fi
exec "$WHIT_BRIDGE" "$TEST/browser.py" "$@"
''')
        (self.root/'browser.py').write_text('''
import json, os, sys, time, urllib.request
assert sys.argv[4:] == ['-', 'android']
url = sys.stdin.read()
assert url.startswith('http://127.0.0.1:')
for _ in range(100):
    with urllib.request.urlopen(url+'sessions', timeout=2) as r:
        status = json.load(r)
    assert status['ios'] is False
    if status['android']:
        sys.exit(int(os.environ['DRIVER']))
    time.sleep(.02)
sys.exit(2)
''')
        self.tool('bash', '''
[ "$WHIT_STORIES_SMOKE" = 1 ] || exit 1
/bin/mkdir -p "$2"
trap 'echo "$CLEANUP" > "$2/cleanup.json"; exit 143' TERM
echo http://127.0.0.1:5000/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/
/bin/sleep 20 &
wait
''')
        for driver, cleanup, expected in [(0, '{"ok":true}', 0), (1, '{"ok":true}', 1),
                                          (0, '{"ok":false}', 1), (0, 'garbage', 1)]:
            with self.subTest(driver=driver, cleanup=cleanup):
                self.env.update(DRIVER=str(driver), CLEANUP=cleanup)
                p = self.cli('doctor', '--only', 'android', '--smoke')
                self.assertEqual(p.returncode, expected, p.stdout)
                self.assertIn('Temporary device cleanup', p.stdout)
                self.assertNotIn('http://127.0.0.1', p.stdout)
                self.assertNotIn('aaaaaaaaaaaa', p.stdout)


if __name__ == '__main__':
    unittest.main()
