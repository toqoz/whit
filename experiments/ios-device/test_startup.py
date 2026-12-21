"""Run the viewer launcher with a disposable fake simctl, without Xcode."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class StartupTest(unittest.TestCase):
    def run_viewer(self, operation, code, failures, smoke=False):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/'Data/Documents').mkdir(parents=True)
            for command in ('xcodebuild', 'sw_vers', 'codesign'):
                (root/command).symlink_to(shutil.which('true'))
            tool = root/'xcrun'
            tool.write_text("""#!/bin/bash
set -eu
if [[ $1 == --sdk ]]; then exit 0; fi
[[ $1 == simctl ]]
echo "$2" >> "$TEST/calls"
if [[ $2 == "$FAIL" && $(grep -cx "$FAIL" "$TEST/calls") -le $COUNT ]]; then
    echo "partial output"
    exit "$CODE"
fi
case $2 in
    list)
        case $3 in
            runtimes) echo '{"runtimes":[{"isAvailable":true,"version":"27.2","identifier":"com.apple.CoreSimulator.SimRuntime.iOS-27-2"}]}' ;;
            devices) echo '{"devices":{"iOS":[{"udid":"another-device"}]}}' ;;
            *) exit 1 ;;
        esac ;;
    create)
        [[ $4 == com.apple.CoreSimulator.SimDeviceType.iPhone-17 ]]
        [[ $5 == com.apple.CoreSimulator.SimRuntime.iOS-27-2 ]]
        echo test-udid ;;
    *) [[ $3 == test-udid ]] ;;
esac
if [[ $2 == get_app_container ]]; then echo "$TEST/Data"; fi
if [[ $2 == launch ]]; then
    [[ -p "$TEST/Data/Documents/switch" ]]
    echo ready > "$TEST/Data/Documents/geometry.txt"
fi
""")
            tool.chmod(0o755)
            bridge = root/'bridge'
            bridge.write_text('#!/bin/bash\necho ready\nsleep 1\n')
            bridge.chmod(0o755)
            env = dict(os.environ, PATH=tmp+os.pathsep+os.environ['PATH'], TEST=tmp,
                       DEVELOPER_DIR=tmp, BACKEND='browser', WHIT_VIEWER_ORIGIN='http://127.0.0.1:1234',
                       WHIT_BRIDGE=str(bridge), TEST_BROWSER='0', FAIL=operation,
                       CODE=str(code), COUNT=str(failures), WHIT_STORIES_SMOKE=str(int(smoke)))
            result = subprocess.run(['bash', Path(__file__).with_name('run.sh'), root/'out'],
                                    env=env, text=True, capture_output=True, timeout=15)
            calls = (root/'calls').read_text().splitlines()
            self.assertEqual(calls.count('create'), 1)
            if smoke:
                self.assertEqual(calls[-3:], ['shutdown', 'delete', 'list'])
                cleanup = json.loads((root/'out/cleanup.json').read_text())
                self.assertEqual(cleanup['udid'], 'test-udid')
                self.assertIs(cleanup['ok'], operation != 'delete')
            else:
                self.assertEqual(calls[-2:], ['shutdown', 'delete'])
                self.assertFalse((root/'out/cleanup.json').exists())
            return result, calls

    def test_smoke_requires_successful_delete(self):
        for operation, expected in [('none', 0), ('delete', 1)]:
            with self.subTest(operation=operation):
                result, _ = self.run_viewer(operation, 2, 1, smoke=True)
                self.assertEqual(result.returncode, expected, result.stderr)

    def test_recover_after_boot(self):
        for operation in ('install', 'get_app_container'):
            with self.subTest(operation=operation):
                result, calls = self.run_viewer(operation, 53, 2)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(calls.count(operation), 3)
                self.assertEqual(calls.count('launch'), 1)
                self.assertNotIn('partial output', result.stdout)
                self.assertIn('simctl '+operation, result.stderr)

    def test_bounded_failure_and_no_relaunch(self):
        for op, code, count in [('install', 53, 3), ('get_app_container', 2, 1), ('launch', 53, 1)]:
            with self.subTest(operation=op):
                result, calls = self.run_viewer(op, code, 5)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual(calls.count(op), count)


if __name__ == '__main__':
    unittest.main()
