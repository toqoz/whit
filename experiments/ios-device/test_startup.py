"""Run the viewer launcher with a disposable fake simctl, without Xcode."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest


class StartupTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = self.root = Path(tmp.name).resolve()
        (root/'pool').mkdir(mode=0o700)
        for command in ('sw_vers', 'codesign'):
            (root/command).symlink_to(shutil.which('true'))
        (root/'xcodebuild').write_text('#!/bin/bash\necho Xcode 27.3\necho Build version 27C47\n')
        (root/'xcodebuild').chmod(0o755)
        tool = root/'xcrun'
        tool.write_text("""#!/bin/bash
set -eu
if [[ $1 == --sdk ]]; then
    if [[ $3 == --show-sdk-version ]]; then echo 27.3
    elif [[ $2 == iphonesimulator && $3 == swiftc ]]; then
        [[ -s "${@: -3:1}" ]] # the UIKit object
        echo binary > "${!#}"
    elif [[ $2 == iphonesimulator && $3 == clang ]]; then
        echo compile >> "$TEST/calls"
        echo binary > "${!#}"
    elif [[ $2 == macosx && $3 == clang ]]; then
        echo host >> "$TEST/calls"
        echo partial > "${!#}"
        if [[ ${FAIL:-none} == host ]]; then exit "$CODE"; fi
        echo binary > "${!#}"
    fi
    exit 0
fi
[[ $1 == simctl ]]
echo "$2" >> "$TEST/calls"
if [[ $2 == "${FAIL:-none}" && $(grep -cx "$FAIL" "$TEST/calls") -le $COUNT ]]; then
    echo "partial output"
    exit "$CODE"
fi
runtime=com.apple.CoreSimulator.SimRuntime.iOS-27-2
if [[ $2 != list && $2 != create ]]; then [[ $3 == "$UDID" ]]; fi
case $2 in
    list)
        case $3 in
            runtimes)
                if [[ -n "${HANG:-}" ]]; then exec sleep 30; fi
                printf '{"runtimes":[{"isAvailable":true,"version":"27.2","identifier":"%s"}]}' "$runtime" ;;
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
    shutdown) echo Shutdown > "$TEST/state"; rm -f "$TEST/running" ;;
    terminate) rm "$TEST/running" ;;
    delete) rm "$TEST/name"; rm -f "$TEST/app" ;;
    install)
        mkdir -p "$TEST/Pad.app"
        cp "$4/Pad" "$4/Info.plist" "$TEST/Pad.app/"
        if [[ ! -f "$TEST/app" ]]; then
            mktemp -d "$TEST/Data.XXXXXX" > "$TEST/app"
            mkdir "$(cat "$TEST/app")/Documents"
        fi ;;
    uninstall) rm "$TEST/app"; rm -f "$TEST/running" ;;
    get_app_container)
        [[ -f "$TEST/app" ]]
        case $5 in
            data) cat "$TEST/app" ;;
            app) echo "$TEST/Pad.app" ;;
            *) exit 1 ;;
        esac ;;
    launch)
        docs="$(cat "$TEST/app")/Documents"
        [[ -p "$docs/switch" && ! -e "$TEST/running" ]]
        for name in session.txt stories.json geometry.txt touches.csv guest.csv; do
            [[ ! -e "$docs/$name" ]]
        done
        touch "$TEST/running"
        echo "${GUEST_PID:-$$} 1 0" > "$docs/session.txt"
        echo '[{"id":"button"}]' > "$docs/stories.json"
        echo ready > "$docs/geometry.txt"
        echo contact > "$docs/touches.csv"
        echo draw > "$docs/guest.csv"
        echo "dev.whit.probe.pad: $$" ;;
    *) exit 1 ;;
esac
""")
        tool.chmod(0o755)
        bridge = root/'bridge'
        bridge.write_text('#!/bin/bash\necho ready\nsleep .4\n')
        bridge.chmod(0o755)
        self.env = dict(PATH=str(root)+os.pathsep+os.environ['PATH'], TEST=str(root),
                        UDID='4A7E0020-753E-4F97-A54F-8AE9F755E4DA', DEVELOPER_DIR=str(root),
                        BACKEND='browser', WHIT_VIEWER_ORIGIN='http://127.0.0.1:1234',
                        WHIT_BRIDGE=str(bridge), TEST_BROWSER='0', WHIT_STORIES_IOS_CACHE=str(root/'cache'))

    def launch(self, operation='none', code=2, failures=1, smoke=False, trial='', keep=False,
               booted=False, cached=False):
        env = dict(self.env, FAIL=operation, CODE=str(code), COUNT=str(failures),
                   WHIT_STORIES_SMOKE=str(int(smoke or bool(trial))), WHIT_STORIES_TRIAL=trial,
                   WHIT_STORIES_KEEP_APP=str(int(keep)), WHIT_STORIES_KEEP_BOOTED=str(int(booted)))
        if trial:
            env['WHIT_STORIES_POOL'] = str(self.root/'pool')
        (self.root/'calls').write_text('')
        out = Path(tempfile.mkdtemp(dir=self.root))
        here = Path(__file__).parent
        cmd = [sys.executable, here/'ios_cache.py', 'run'] if cached else ['bash', here/'run.sh']
        result = subprocess.run([*cmd, out], env=env, text=True, capture_output=True, timeout=15)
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

    def cached_viewer(self, *, reuse=False, smoke=False):
        result, calls, _ = self.launch(cached=True, smoke=smoke)
        self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
        self.assertEqual(calls.count('compile'), int(not reuse))
        self.assertEqual(calls.count('install'), int(not reuse))
        self.assertIn('get_app_container', calls)
        self.assertIn('Fixture reused' if reuse else 'Fixture installed', result.stdout)
        # The viewer needs the list before it learns the endpoint.
        self.assertLess(result.stdout.index('Stories [{"id":"button"}]\n'), result.stdout.index('ready\n'))
        self.assertEqual(calls.count('launch'), 1)
        self.assertEqual(calls.count('shutdown'), 1)
        self.assertNotIn('delete', calls)
        self.assertNotIn('uninstall', calls)
        self.assertEqual((self.root/'state').read_text().strip(), 'Shutdown')
        return calls

    def test_cached_viewer_reuses_the_installation_and_clean_is_idempotent(self):
        self.assertIn('create', self.cached_viewer())
        self.assertNotIn('create', self.cached_viewer(reuse=True))
        for _ in range(2):
            result = subprocess.run([sys.executable, Path(__file__).parents[1]/'stories.py',
                                     'clean', '--only', 'ios'], env=self.env,
                                    text=True, capture_output=True, timeout=15)
            self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
            self.assertFalse((self.root/'name').exists())
            self.assertEqual((self.root/'calls').read_text().splitlines().count('delete'), 1)

    def test_cached_viewer_compiles_the_host_once_per_toolchain_and_flags(self):
        pool = self.root/'cache/whit-stories-ios'

        def launch(builds, **options):
            result, calls, _ = self.launch(cached=True, **options)
            self.assertEqual(calls.count('host'), builds)
            return result, [path.name for path in pool.glob('host-*')]

        def check(builds, **options):
            result, hosts = launch(builds, **options)
            self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
            self.assertEqual(len(hosts), 1)
            return hosts

        first = check(1)
        self.assertEqual(check(0), first)
        (self.root/'xcodebuild').write_text('#!/bin/bash\necho Xcode 27.4\n')
        # A failed build must not be mistaken for a finished one.
        result, hosts = launch(1, operation='host')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(hosts, ([], ['host-partial']))
        second = check(1)
        self.assertNotEqual(second, first)
        self.env['WHIT_TEST_REDRAW'] = '1'
        self.assertNotEqual(check(1, smoke=True), second)
        result = subprocess.run([sys.executable, Path(__file__).parent/'ios_cache.py', 'clean'],
                                env=self.env, text=True, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(pool.glob('host-*')), [])

    def test_failed_preparation_stops_the_runtime_listing_without_a_device(self):
        result, calls, _ = self.launch('list')
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn('create', calls)
        # The listing holds our output pipe. It must not outlive the launcher.
        self.env['HANG'] = '1'
        (self.root/'xcodebuild').write_text('#!/bin/bash\nexit 1\n')
        started = time.monotonic()
        result, calls, _ = self.launch()
        self.assertNotEqual(result.returncode, 0)
        self.assertLess(time.monotonic()-started, 10)
        self.assertNotIn('create', calls)

    def test_viewer_signal_holds_the_lock_through_shutdown_and_allows_reuse(self):
        here = Path(__file__).parent
        bridge = self.root/'bridge'
        script = bridge.read_text()
        bridge.write_text('#!/bin/bash\necho ready\ntouch "$TEST/live"\nexec sleep 60\n')
        command = [sys.executable, here/'ios_cache.py', 'run', self.root/'active']
        with subprocess.Popen(command, env=self.env, start_new_session=True, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True) as viewer:
            try:
                deadline = time.monotonic() + 10
                while not (self.root/'live').exists():
                    if viewer.poll() is not None or time.monotonic() > deadline:
                        self.fail('Viewer never reached the bridge')
                    time.sleep(.05)
                clean = subprocess.run([sys.executable, here.parent/'stories.py', 'clean'],
                                       env=self.env, text=True, capture_output=True, timeout=10)
                self.assertNotEqual(clean.returncode, 0)
                self.assertIn('in use', clean.stderr)
                os.killpg(viewer.pid, signal.SIGTERM)
                output, _ = viewer.communicate(timeout=10)
                self.assertEqual(viewer.returncode, 143, output)
            finally:
                if viewer.poll() is None:
                    os.killpg(viewer.pid, signal.SIGKILL)
                bridge.write_text(script)
        self.assertEqual((self.root/'state').read_text().strip(), 'Shutdown')
        self.cached_viewer(reuse=True)

    def test_cached_viewer_rebuilds_for_changed_bundle_flags_or_container(self):
        self.cached_viewer()
        (self.root/'Pad.app/Pad').write_text('replaced')
        self.assertNotIn('create', self.cached_viewer())
        self.assertNotIn('create', self.cached_viewer(smoke=True))
        docs = Path((self.root/'app').read_text().strip())/'Documents'
        docs.rename(self.root/'old')
        docs.mkdir()
        self.assertNotIn('create', self.cached_viewer(smoke=True))
        (self.root/'app').unlink()
        self.assertNotIn('create', self.cached_viewer(smoke=True))

    def test_cached_launch_failure_shuts_down_and_forces_rebuild(self):
        self.cached_viewer()
        result, calls, _ = self.launch('launch', cached=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls.count('launch'), 1)
        self.assertIn('shutdown', calls)
        docs = Path((self.root/'app').read_text().strip())/'Documents'
        self.assertEqual(list(docs.iterdir()), [])
        self.cached_viewer()

    def test_reuse_installed_fixture_across_shutdowns_and_hot_relaunches(self):
        trials = ('seed', 'warm', 'prepared', 'direct', 'direct', 'prepared', 'hot', 'hot', 'warm')
        for i, trial in enumerate(trials):
            with self.subTest(step=i, trial=trial):
                following = trials[i+1] if i+1 < len(trials) else None
                keep = following in ('prepared', 'direct', 'hot')
                booted = following == 'hot'
                result, calls, out = self.launch(trial=trial, keep=keep, booted=booted)
                self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
                self.assertEqual(calls.count('create'), int(i == 0))
                self.assertEqual(calls.count('host'), int(i == 0))
                self.assertIn('Host ready', result.stdout)
                self.assertEqual(calls.count('bootstatus'), int(trial != 'hot'))
                self.assertEqual('Fixture already booted' in result.stdout, trial == 'hot')
                reuse = trial in ('prepared', 'direct', 'hot')
                self.assertEqual(calls.count('install'), int(not reuse))
                self.assertEqual(calls.count('get_app_container'), int(trial != 'direct'))
                self.assertEqual('Fixture reused' in result.stdout, reuse)
                self.assertEqual('Fixture installed' in result.stdout, not reuse)
                self.assertEqual('Fixture container located' in result.stdout, trial != 'direct')
                self.assertIn('Fixture launched', result.stdout)
                self.assertEqual(calls.count('launch'), 1)
                self.assertEqual(calls.count('uninstall'), int(not keep))
                self.assertEqual(calls.count('terminate'), int(booted))
                self.assertEqual(calls.count('shutdown'), int(not booted))
                self.assertNotIn('delete', calls)
                cleanup = json.loads((out/'cleanup.json').read_text())
                self.assertTrue(cleanup['ok'])
                self.assertEqual(cleanup['state'], 'Booted' if booted else 'Shutdown')
                self.assertIs(cleanup['retained'], keep)
                self.assertIs(cleanup['uninstalled'], not keep)

    def test_failed_hot_relaunch_shuts_down_and_never_reinstalls(self):
        result, _, _ = self.launch(trial='seed', keep=True, booted=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        result, calls, _ = self.launch('launch', trial='hot', keep=True, booted=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn('bootstatus', calls)
        self.assertNotIn('install', calls)
        self.assertEqual(calls.count('launch'), 1)
        self.assertIn('shutdown', calls)

    def test_terminate_failure_cannot_claim_a_hot_handoff(self):
        result, calls, out = self.launch('terminate', trial='seed', keep=True, booted=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls.count('terminate'), 1)
        self.assertIn('shutdown', calls)
        self.assertFalse((self.root/'pool/retained.json').exists())
        if (out/'cleanup.json').exists():
            self.assertFalse(json.loads((out/'cleanup.json').read_text())['ok'])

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
