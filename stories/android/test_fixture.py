"""The default preview builds from a clean checkout and can reuse that exact APK."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import fixture


class FixtureTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        files = ['gradlew', 'app/build.gradle.kts', 'settings.gradle.kts', 'gradle.properties',
                 'app/src/main/Pad.kt', 'gradle/wrapper/gradle-wrapper.properties']
        for file in files:
            path = root/file
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('v1')
        self.source = root/'app/src/main/Pad.kt'
        self.apk = root/'out/app-debug.apk'
        self.apk.parent.mkdir()
        patches = [patch.object(fixture, 'HERE', root), patch.object(fixture, 'APK', self.apk),
                   patch('fixture.print')]
        for mock in patches:
            mock.start()
            self.addCleanup(mock.stop)

    def test_reuse_only_matching_build_inputs_and_apk(self):
        def assemble(command, cwd, check):
            self.assertEqual(command, [fixture.HERE/'gradlew', ':app:assembleDebug', '--no-daemon'])
            self.assertEqual(cwd, fixture.HERE)
            self.assertTrue(check)
            self.apk.write_bytes(b'apk')

        with patch('fixture.subprocess.run', side_effect=assemble) as gradle:
            self.assertFalse(fixture.current())
            fixture.prepare()
            self.source.touch()
            fixture.prepare()
            self.assertEqual(gradle.call_count, 1)
            for change in (lambda: self.source.write_text('v2'), self.source.unlink,
                           lambda: (fixture.HERE/'gradle.properties').write_text('v2'),
                           lambda: self.apk.write_bytes(b'other'), self.apk.unlink):
                change()
                self.assertFalse(fixture.current())
                fixture.prepare()
                self.assertTrue(fixture.current())
            self.assertEqual(gradle.call_count, 6)

    def test_failed_build_or_edit_during_build_cannot_publish_an_old_apk(self):
        self.apk.write_bytes(b'old')
        with patch('fixture.subprocess.run', side_effect=subprocess.CalledProcessError(1, 'gradlew')):
            with self.assertRaises(subprocess.CalledProcessError):
                fixture.prepare()
        self.assertFalse(fixture.current())
        with patch('fixture.subprocess.run', side_effect=lambda *a, **k: self.source.unlink()):
            with self.assertRaisesRegex(RuntimeError, 'changed'):
                fixture.prepare()
        self.assertFalse(fixture.current())
