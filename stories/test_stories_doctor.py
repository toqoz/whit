"""Exercise the real doctor CLI without downloading tools or starting a device."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import stories
import stories_benchmark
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
        try:
            return subprocess.run([sys.executable, stories.__file__, *args], env=self.env,
                                  text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  timeout=60)
        except subprocess.TimeoutExpired as error:
            self.fail(f'Launcher timed out. Last output: {error.output!r}')

    def test_only_is_offline_and_never_launches(self):
        result = self.cli('doctor', '--only', 'android', '--emulator')
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn('25.0.5.1', result.stdout)
        self.assertNotIn('[ios]', result.stdout)
        self.assertNotIn('npm', result.stdout)
        self.assertFalse((self.root/'started').exists())
        self.assertEqual(self.cli('--smoke').returncode, 2)
        self.assertEqual(self.cli('doctor', '--benchmark').returncode, 2)
        self.assertEqual(self.cli('clean', '--only', 'android').returncode, 2)
        self.assertEqual(self.cli('clean', '--smoke').returncode, 2)
        self.assertEqual(self.cli('--fresh', '--only', 'android').returncode, 2)

    def test_ios_viewer_reuses_but_instrumented_smoke_is_isolated_by_default(self):
        with patch.dict(os.environ, dict(WHIT_STORIES_IOS_POOL='old', WHIT_STORIES_KEEP_BOOTED='1'),
                        clear=True), patch('stories.diagnose', return_value=['ios']), \
                patch('stories.session', return_value=0) as session:
            for smoke, fresh, expected in [(False, False, '1'), (False, True, '0'), (True, False, '0')]:
                stories.main(only='ios', doctor=smoke, smoke=smoke, fresh=fresh)
                env = session.call_args.args[2]
                self.assertEqual(env['WHIT_STORIES_REUSE_IOS'], expected)
                self.assertNotIn('WHIT_STORIES_IOS_POOL', env)
                self.assertNotIn('WHIT_STORIES_KEEP_BOOTED', env)
            os.environ['WHIT_STORIES_IOS_CACHE'] = str(self.root)
            stories.main(only='ios', doctor=True, smoke=True)
            self.assertEqual(session.call_args.args[2]['WHIT_STORIES_REUSE_IOS'], '1')

    def test_apksim_is_the_default_and_never_falls_back_silently(self):
        self.env['WHIT_STORIES_APKSIM'] = '0'
        for args in ([], ['--apksim']):
            probe = self.cli('doctor', '--only', 'android', *args)
            self.assertEqual(probe.returncode, 1, probe.stdout)
            self.assertIn('Android CLI on PATH', probe.stdout)
            self.assertIn('--emulator', probe.stdout)
            self.assertNotIn('Hardware acceleration', probe.stdout)
        self.tool('android', 'echo unexpected-launch > "$TEST/started"')
        self.tool('lsof', 'exit 1')
        for flag in ('--apksim', '--emulator'):
            self.assertEqual(self.cli('--only', 'ios', flag).returncode, 2)
        self.assertEqual(self.cli('doctor', '--emulator', '--apksim').returncode, 2)
        self.assertFalse((self.root/'started').exists())

    def test_all_missing_tools_reported_before_smoke(self):
        self.env.update(WHIT_BRIDGE='/missing', JAVA_HOME='/missing',
                        ANDROID_HOME='/missing', CHROMIUM_PATH='/missing')
        result = self.cli('doctor', '--smoke', '--only', 'android', '--emulator')
        self.assertEqual(result.returncode, 1)
        for name in ('WHIT_BRIDGE', 'JAVA_HOME', 'ANDROID_HOME', 'Node', 'npm', 'CHROMIUM_PATH'):
            self.assertIn(name, result.stdout)
        self.assertFalse((self.root/'started').exists())

    def test_partial_readiness_keeps_healthy_side_and_fails_overall(self):
        with patch('stories.diagnose', return_value=['android']), patch('stories.cleaned', return_value=True), \
             patch('stories.run', return_value=0) as run, patch('stories.print'):
            self.assertEqual(stories.main(doctor=True, smoke=True), 1)
            self.assertEqual(run.call_args.args[3], ['android'])

    def test_recreation_requires_the_same_contact_to_continue(self):
        out = self.root
        for rows, expected in [
                ('5,B,.2,.7,1,1\n5,C,.2,.7,2,1\n5,R,.2,.7,3,1\n6,M,.3,.6,4,1', True),
                ('5,B,.2,.7,1,1\n5,C,.2,.7,2,1\n5,R,.3,.7,3,1', False),
                ('5,B,.2,.7,1,1\n6,E,.2,.7,2,1', False), ('', False)]:
            (out/'contacts.csv').write_text(rows)
            with self.subTest(rows=rows):
                self.assertIs(stories.android_trace(out), expected)
        (out/'contacts.csv').unlink()
        self.assertFalse(stories.android_trace(out))

    def test_loopback_launch_never_waits_for_reverse_dns(self):
        with patch('socket.getfqdn', side_effect=TimeoutError('stalled resolver')), \
             patch('stories.run', return_value=0) as run:
            self.assertEqual(stories.session(None, ['ios'], {}, False), 0)
            server = run.call_args.args[0]
            self.assertEqual(server.authority, f'127.0.0.1:{server.server_port}')

    def test_sdk_default_matches_the_launcher(self):
        with patch.dict(os.environ, {}, clear=True), patch('sys.platform', 'darwin'), \
             patch('stories_probe.Path.home', return_value=self.root):
            sdk = self.root/'Library/Android/sdk'
            sdk.mkdir(parents=True)
            self.assertEqual(stories_probe.environment()['ANDROID_HOME'], str(sdk.resolve()))
            os.environ['ANDROID_SDK_ROOT'] = str(self.root/'custom')
            self.assertEqual(stories_probe.environment()['ANDROID_HOME'], str((self.root/'custom').resolve()))

    def test_launcher_passes_one_sdk_path_through_home_manager_symlinks(self):
        link = self.root/'android'
        sdk = self.root/'sdk'
        link.symlink_to(sdk, target_is_directory=True)
        for home in (link, sdk, None):
            with self.subTest(home=home), patch.dict(os.environ, self.env, clear=True), \
                 patch('stories.session', return_value=0) as session:
                os.environ['ANDROID_SDK_ROOT'] = str(link)
                if home:
                    os.environ['ANDROID_HOME'] = str(home)
                else:
                    del os.environ['ANDROID_HOME']
                self.assertEqual(stories.main(only='android', apksim=False), 0)
                child = session.call_args.args[2]
                self.assertEqual(child['ANDROID_HOME'], str(sdk.resolve()))
                self.assertNotIn('ANDROID_SDK_ROOT', child)
                self.assertEqual(os.environ['ANDROID_SDK_ROOT'], str(link))

    def test_conflicting_sdk_roots_fail_before_gradle(self):
        self.env['ANDROID_SDK_ROOT'] = str(self.root/'other')
        for command in (['doctor'], []):
            result = self.cli(*command, '--only', 'android', '--emulator')
            self.assertEqual(result.returncode, 1, result.stdout)
            self.assertIn('ANDROID_HOME', result.stdout)
            self.assertIn('unset ANDROID_SDK_ROOT', result.stdout)
            self.assertFalse((self.root/'started').exists())

    def test_ios_redraw_requires_same_point_without_replaying_the_touch(self):
        guest = self.root/'guest.csv'
        (self.root/'host.log').write_text('private\nStories redraw id=4\nStories omitted move id=8\n'
                                         'Stories retry move id=8 hid=99\n')
        for events, ok in [('MSRDE', True), ('MSE', False), ('MSRMDE', False),
                           ('MSRXE', False)]:
            guest.write_text(''.join(f'{e},1,.625,.4\n' if e != 'X' else 'D,1,.5,.5\n'
                                     for e in events))
            with self.subTest(events=events), patch('stories.print') as output:
                self.assertEqual(stories.ios_trace(self.root, True, True), ok)
                logged = str(output.call_args_list)
                self.assertIn('M,1,.625,.4', logged)
                self.assertIn('Stories redraw id=4', logged)
                self.assertNotIn('private', logged)

    def test_ios_recovery_requires_exactly_one_retry_for_the_dropped_move(self):
        (self.root/'guest.csv').write_text('S,1,.625,.4\nR,2,.625,.4\nD,3,.625,.4\n')
        for count in (0, 1, 2):
            (self.root/'host.log').write_text('Stories omitted move id=8\n' +
                                             'Stories retry move id=8 hid=12\n' * count)
            with self.subTest(count=count), patch('stories.print'):
                self.assertEqual(stories.ios_trace(self.root, False, True), count == 1)

    def test_default_benchmark_runs_three_fresh_processes(self):
        trials = []

        def session(commands, platforms, env, smoke, timings):
            trials.append(env['WHIT_STORIES_TRIAL'])
            timings.update(boot_start=1, boot_end=2, ready=3, frame=4, press=5)
            return 0

        with patch('stories.diagnose', return_value=['android']), patch('stories.session', session), \
                patch('stories_benchmark.print'):
            self.assertEqual(stories.main(only='android', doctor=True, smoke=True, benchmark=True), 0)
        self.assertEqual(trials, ['apksim'] * 3)

    def test_ios_benchmark_brackets_reuse_and_rejects_reinstall(self):
        trials = []

        def session(commands, platforms, env, smoke, timings):
            trial = env['WHIT_STORIES_TRIAL']
            trials.append((trial, env['WHIT_STORIES_KEEP_APP'], env['WHIT_STORIES_KEEP_BOOTED']))
            if trial == 'hot':
                timings.update(hot=1)
            else:
                timings.update(boot_start=1, boot_end=3)
            timings.update(launched=5, ready=6, frame=7, press=8)
            if trial != 'direct' or env.get('EXTRA_LOOKUP'):
                timings['container'] = 4
            timings['reused' if trial in ('prepared', 'direct', 'hot') else 'installed'] = 4
            if trial == 'prepared' and env.get('FALLBACK'):
                timings['installed'] = 4
            return 0

        with patch('stories_benchmark.print') as log:
            self.assertEqual(stories_benchmark.compare('ios', {}, session), 0)
            self.assertIn('hot 8.00s', log.call_args.args[0])
            self.assertEqual(trials, [('seed', '0', '0'), ('warm', '1', '0'), ('prepared', '1', '0'),
                                      ('direct', '1', '0'), ('direct', '1', '0'), ('prepared', '1', '1'),
                                      ('hot', '1', '1'), ('hot', '0', '0'), ('warm', '0', '0'),
                                      ('clone', '0', '0')])
            trials.clear()
            self.assertEqual(stories_benchmark.compare('ios', {'FALLBACK': '1'}, session), 1)
            self.assertEqual(len(trials), 3)
            trials.clear()
            self.assertEqual(stories_benchmark.compare('ios', {'EXTRA_LOOKUP': '1'}, session), 1)
            self.assertEqual(len(trials), 4)

    def test_hot_benchmark_requires_booted_relaunch_evidence(self):
        times = dict(hot=1, container=2, reused=3, launched=4, ready=5, frame=6, press=7)
        self.assertTrue(stories_benchmark.complete('ios', 'hot', times))
        for missing in times:
            partial = times.copy()
            del partial[missing]
            self.assertFalse(stories_benchmark.complete('ios', 'hot', partial), missing)
        for extra in ('installed', 'boot_start', 'boot_end'):
            self.assertFalse(stories_benchmark.complete('ios', 'hot', {**times, extra: 1}), extra)

    def test_smoke_requires_driver_and_teardown(self):
        self.tool('npm', 'exit 0')
        self.tool('node', '''
if [ "$1" = --version ]; then echo v22.0.0; exit; fi
exec "$WHIT_BRIDGE" "$TEST/browser.py" "$@"
''')
        (self.root/'browser.py').write_text('''
import http.client, json, os, sys, time, urllib.parse
assert sys.argv[4:] == ['-', 'android']
url = urllib.parse.urlsplit(sys.stdin.read())
assert url.hostname == '127.0.0.1'
conn = http.client.HTTPConnection(url.netloc, timeout=5)
for _ in range(100):
    conn.request('GET', url.path+'sessions')
    with conn.getresponse() as r:
        status = json.load(r)
    assert status['ios'] is False
    if status['android']:
        print('[android] OK  First frame')
        if 'NO_PRESS' not in os.environ:
            print('[android] OK  First press')
        sys.exit(int(os.environ['DRIVER']))
    time.sleep(.02)
sys.exit(2)
''')
        self.tool('bash', 'exec "$WHIT_BRIDGE" "$TEST/device.py" "$2"')
        (self.root/'device.py').write_text('''
import os, signal, sys
from pathlib import Path
assert os.environ['WHIT_STORIES_SMOKE'] == '1'
out = Path(sys.argv[1])
out.mkdir()
def stop(*_):
    (out/'cleanup.json').write_text(os.environ['CLEANUP'])
    sys.exit(143)
signal.signal(signal.SIGTERM, stop)
signal.alarm(45)
if 'WHIT_STORIES_TRIAL' in os.environ:
    with (Path(os.environ['TEST'])/'pool').open('a') as log:
        print(os.environ['WHIT_STORIES_POOL'], file=log)
    print('Boot starting')
    print('Boot complete')
print('http://127.0.0.1:5000/'+'a'*32+'/', flush=True)
signal.pause()
''')
        for driver, cleanup, expected in [(0, '{"ok":true}', 0), (1, '{"ok":true}', 1),
                                          (0, '{"ok":false}', 1), (0, 'garbage', 1)]:
            with self.subTest(driver=driver, cleanup=cleanup):
                self.env.update(DRIVER=str(driver), CLEANUP=cleanup)
                p = self.cli('doctor', '--only', 'android', '--emulator', '--smoke')
                self.assertEqual(p.returncode, expected, p.stdout)
                self.assertIn('Temporary device cleanup', p.stdout)
                self.assertNotIn('http://127.0.0.1', p.stdout)
                self.assertNotIn('aaaaaaaaaaaa', p.stdout)

        self.env.update(DRIVER='0', CLEANUP='{"ok":true}')
        for skip in (False, True):
            if skip:
                self.env['NO_PRESS'] = '1'
            p = self.cli('doctor', '--only', 'android', '--emulator', '--smoke', '--benchmark')
            self.assertEqual(p.returncode, int(skip), p.stdout)
            self.assertEqual(p.stdout.count('"press":'), 0 if skip else 7)
            pools = (self.root/'pool').read_text().splitlines()
            self.assertEqual(len(set(pools)), 2 if skip else 1)
            self.assertFalse(any(Path(path).exists() for path in pools))


if __name__ == '__main__':
    unittest.main()
