"""Run the viewer launcher with a disposable fake simctl, without Xcode."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class StartupTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = self.root = Path(tmp.name).resolve()
        (root/'pool').mkdir(mode=0o700)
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
runtime=com.apple.CoreSimulator.SimRuntime.iOS-27-2
if [[ $2 != list && $2 != create ]]; then [[ $3 == "$UDID" ]]; fi
case $2 in
    list)
        case $3 in
            runtimes) printf '{"runtimes":[{"isAvailable":true,"version":"27.2","identifier":"%s"}]}' "$runtime" ;;
            devices)
                if [[ -f "$TEST/name" ]]; then
                    printf '{"devices":{"%s":[{"udid":"%s","name":"%s","state":"%s"}]}}' \\
                        "$runtime" "$UDID" "$(cat "$TEST/name")" "$(cat "$TEST/state")"
                else
                    printf '{"devices":{"%s":[]}}' "$runtime"
                fi ;;
            *) exit 1 ;;
        esac ;;
    create)
        [[ $4 == com.apple.CoreSimulator.SimDeviceType.iPhone-17 && $5 == "$runtime" ]]
        echo "$3" > "$TEST/name"
        echo Shutdown > "$TEST/state"
        echo "$UDID" ;;
    bootstatus) echo Booted > "$TEST/state" ;;
    shutdown) echo Shutdown > "$TEST/state" ;;
    delete) rm "$TEST/name" ;;
    install)
        mktemp -d "$TEST/Data.XXXXXX" > "$TEST/app"
        mkdir "$(cat "$TEST/app")/Documents" ;;
    uninstall) rm "$TEST/app" ;;
    get_app_container) cat "$TEST/app" ;;
    launch)
        docs="$(cat "$TEST/app")/Documents"
        [[ -p "$docs/switch" ]]
        for name in session.txt geometry.txt touches.csv guest.csv; do
            [[ ! -e "$docs/$name" ]]
        done
        echo "${GUEST_PID:-12345} 1 0" > "$docs/session.txt"
        echo ready > "$docs/geometry.txt"
        echo contact > "$docs/touches.csv"
        echo draw > "$docs/guest.csv"
        echo 'dev.whit.probe.pad: 12345' ;;
    *) exit 1 ;;
esac
""")
        tool.chmod(0o755)
        bridge = root/'bridge'
        bridge.write_text('#!/bin/bash\necho ready\nsleep 1\n')
        bridge.chmod(0o755)
        self.env = dict(PATH=str(root)+os.pathsep+os.environ['PATH'], TEST=str(root),
                        UDID='4A7E0020-753E-4F97-A54F-8AE9F755E4DA', DEVELOPER_DIR=str(root),
                        BACKEND='browser', WHIT_VIEWER_ORIGIN='http://127.0.0.1:1234',
                        WHIT_BRIDGE=str(bridge), TEST_BROWSER='0', WHIT_STORIES_POOL=str(root/'pool'))

    def launch(self, operation='none', code=2, failures=1, smoke=False, trial='', keep=False):
        env = dict(self.env, FAIL=operation, CODE=str(code), COUNT=str(failures),
                   WHIT_STORIES_SMOKE=str(int(smoke or bool(trial))), WHIT_STORIES_TRIAL=trial,
                   WHIT_STORIES_KEEP_APP=str(int(keep)))
        (self.root/'calls').write_text('')
        out = Path(tempfile.mkdtemp(dir=self.root))
        result = subprocess.run(['bash', Path(__file__).with_name('run.sh'), out],
                                env=env, text=True, capture_output=True, timeout=15)
        return result, (self.root/'calls').read_text().splitlines(), out

    def run_viewer(self, operation, code, failures, smoke=False):
        result, calls, out = self.launch(operation, code, failures, smoke)
        self.assertEqual(calls.count('create'), 1)
        if smoke:
            self.assertEqual(calls[-3:], ['shutdown', 'delete', 'list'])
            cleanup = json.loads((out/'cleanup.json').read_text())
            self.assertEqual(cleanup['udid'], self.env['UDID'])
            self.assertIs(cleanup['ok'], operation != 'delete')
        else:
            self.assertEqual(calls[-2:], ['shutdown', 'delete'])
            self.assertFalse((out/'cleanup.json').exists())
        return result, calls

    def test_reuse_installed_fixture_across_shutdowns(self):
        trials = [('seed', False), ('warm', True), ('prepared', True),
                  ('direct', True), ('direct', True), ('prepared', False), ('warm', False)]
        for i, (trial, keep) in enumerate(trials):
            with self.subTest(step=i, trial=trial):
                result, calls, out = self.launch(trial=trial, keep=keep)
                self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
                self.assertEqual(calls.count('create'), int(i == 0))
                self.assertEqual(calls.count('bootstatus'), 1)
                reuse = trial in ('prepared', 'direct')
                self.assertEqual(calls.count('install'), int(not reuse))
                self.assertEqual(calls.count('get_app_container'), int(trial != 'direct'))
                self.assertEqual('Fixture reused' in result.stdout, reuse)
                self.assertEqual('Fixture installed' in result.stdout, not reuse)
                self.assertEqual('Fixture container located' in result.stdout, trial != 'direct')
                self.assertIn('Fixture launched', result.stdout)
                self.assertEqual(calls.count('launch'), 1)
                self.assertEqual(calls.count('uninstall'), int(not keep))
                self.assertEqual(calls.count('shutdown'), 1)
                self.assertNotIn('delete', calls)
                cleanup = json.loads((out/'cleanup.json').read_text())
                self.assertTrue(cleanup['ok'])
                self.assertEqual(cleanup['state'], 'Shutdown')
                self.assertIs(cleanup['retained'], keep)
                self.assertIs(cleanup['uninstalled'], not keep)

    def test_missing_prepared_container_does_not_fall_back_to_install(self):
        result, _, _ = self.launch(trial='seed', keep=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        result, calls, _ = self.launch('get_app_container', trial='prepared')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('get_app_container', calls)
        self.assertNotIn('install', calls)
        self.assertNotIn('launch', calls)
        self.assertIn('shutdown', calls)

    def test_rejects_geometry_from_a_different_process(self):
        self.env['GUEST_PID'] = '99999'
        result, calls, _ = self.launch(trial='seed')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('fresh UIKit view', result.stderr)
        self.assertEqual(calls.count('launch'), 1)
        self.assertIn('shutdown', calls)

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
