"""Check selection and diagnosis without starting Gradle, adb or an AVD."""
from pathlib import Path
import shlex
import sys
import tempfile
import unittest
from unittest.mock import patch

import android_tools as tools

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))


class AndroidToolsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.sdk = Path(tmp.name).resolve()/'Android SDK'
        self.jdk = Path(tmp.name)/'Java Home'
        self.env = dict(ANDROID_SDK_ROOT=str(self.sdk), JAVA_HOME=str(self.jdk))
        self.manager = self.sdk/'cmdline-tools/12.0/bin/avdmanager'
        self.image = self.sdk/'system-images/android-35/default/arm64-v8a/system.img'
        for file in (self.manager, self.manager.with_name('sdkmanager'), self.image,
                     self.sdk/'platform-tools/adb', self.sdk/'platforms/android-36/android.jar',
                     self.sdk/'build-tools/35.0.0/aapt2', self.sdk/'emulator/emulator',
                     self.jdk/'bin/javac'):
            file.parent.mkdir(parents=True, exist_ok=True)
            file.touch(mode=0o755)

    def checks(self, version='25.0.5.1', acceleration=0):
        results = {}

        def probe(env, *cmd):
            if cmd == (self.jdk/'bin/java', '-XshowSettings:properties', '-version'):
                return f'    java.home = {self.jdk}\n    java.version = {version}\n'
            self.assertEqual(cmd, (self.sdk/'emulator/emulator', '-accel-check'))
            return f'accel:\n{acceleration}\naccel\n'

        with patch('stories_probe.probe', probe), patch('platform.machine', return_value='arm64'):
            tools.check(self.env, lambda ok, label, fix: results.update({label: None if ok else fix}))
        return results

    def test_mac_jdk_25_and_numbered_tools(self):
        self.assertEqual(tools.avdmanager(self.sdk), self.manager)
        results = self.checks()
        self.assertIn('Java 25.0.5.1', results)
        self.assertIn('system-images;android-35;default;arm64-v8a', results)
        self.assertFalse(any(results.values()), results)

    def test_collect_errors_and_quote_only_missing_packages(self):
        self.env.update(WHIT_ANDROID_API='34', WHIT_ABI='x86_64')
        results = self.checks(version='26.0.1', acceleration=12)
        image = 'system-images;android-34;default;x86_64'
        self.assertEqual({k for k, v in results.items() if v},
                         {'Java 26.0.1', 'Hardware acceleration', image})
        self.assertEqual(shlex.split(results[image]), [str(self.manager.with_name('sdkmanager')), image])

    def test_bad_overrides_and_missing_sdk_do_not_hide_java_errors(self):
        self.env.update(ANDROID_HOME=str(self.sdk/'missing'), WHIT_ABI='../bad', WHIT_GPU='invalid')
        (self.jdk/'bin/javac').unlink()
        results = self.checks(version='17.0.1')
        self.assertTrue(results['Java 17.0.1 (javac missing)'])
        self.assertTrue(results[f'Android SDK {self.sdk}/missing'])
        self.assertIn('WHIT_ABI', results['Emulator settings'])
        self.assertIn('WHIT_GPU', results['Emulator settings'])

    def test_apksim_checks_build_tools_only_when_needed(self):
        self.env.update(WHIT_STORIES_APKSIM='1', PATH=str(self.sdk), WHIT_GPU='invalid')
        for tool in ('android', 'lsof'):
            (self.sdk/tool).touch(mode=0o755)
        with patch.object(tools.fixture, 'current', return_value=False) as current, \
                patch.object(sys, 'platform', 'darwin'):
            results = self.checks()
            self.assertFalse(any(results.values()), results)
            self.assertIn('platforms;android-36', results)
            self.assertNotIn('emulator', results)
            self.assertNotIn('Hardware acceleration', results)
            self.assertNotIn('Platform tools (adb)', results)
            current.return_value = True
            self.env.update(ANDROID_HOME='/missing', JAVA_HOME='/missing')
            results = self.checks()
            self.assertIn('Android Stories APK up to date', results)
            self.assertFalse(any(results.values()), results)
            (self.sdk/'lsof').unlink()
            self.assertTrue(self.checks()['lsof'])

    def test_missing_wrapper(self):
        with patch.object(tools, 'HERE', self.sdk):
            self.assertTrue(self.checks()['Gradle 9.3.1 wrapper'])


if __name__ == '__main__':
    unittest.main()
