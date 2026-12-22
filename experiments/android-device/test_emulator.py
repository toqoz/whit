"""Exercise teardown without an SDK, emulator or signals to real processes."""
import os
from pathlib import Path
import signal
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import emulator


class SnapshotTest(unittest.TestCase):
    def test_requires_new_private_pool_for_seed_and_existing_pool_for_warm(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(
                os.environ, WHIT_STORIES_POOL=folder, WHIT_STORIES_SMOKE='1'):
            with self.assertRaises(RuntimeError):
                emulator.benchmark_dir('warm')
            tmp = emulator.benchmark_dir('seed')
            with self.assertRaises(FileExistsError):
                emulator.benchmark_dir('seed')
            self.assertEqual(emulator.benchmark_dir('warm'), tmp)
            os.environ['WHIT_STORIES_SMOKE'] = '0'
            with self.assertRaises(RuntimeError):
                emulator.benchmark_dir('warm')

    @patch('emulator.adb')
    def test_only_clean_restores_count_as_warm(self, adb):
        boot = 'f5a561dc-754a-4d15-b669-ad0944730ced'
        serial = 'emulator-5554'
        with tempfile.TemporaryDirectory() as folder:
            tmp = Path(folder)
            adb.side_effect = [boot, 'OK']
            self.assertEqual(emulator.snapshot('seed', tmp, serial), 'saved')
            adb.assert_called_with('-s', serial, 'emu', 'avd', 'snapshot', 'save', 'whit_ready', timeout=90)
            for _ in range(2):
                adb.side_effect = [boot, '']
                self.assertEqual(emulator.snapshot('warm', tmp, serial), 'restored')
            adb.side_effect = [boot, 'package:dev.whit.stories']
            with self.assertRaisesRegex(RuntimeError, 'already contains'):
                emulator.snapshot('warm', tmp, serial)
            adb.side_effect = ['a' + boot[1:]]
            with self.assertRaisesRegex(RuntimeError, 'cold boot'):
                emulator.snapshot('warm', tmp, serial)


class TeardownTest(unittest.TestCase):
    @patch('emulator.time.sleep')
    @patch('emulator.os.killpg')
    def test_transient_denial_is_not_proof_of_exit(self, killpg, sleep):
        proc = Mock(pid=101)
        killpg.side_effect = [None, PermissionError(), ProcessLookupError()]
        self.assertTrue(emulator.stop_group(proc))
        self.assertEqual(killpg.call_args_list, [
            call(101, signal.SIGTERM), call(101, 0), call(101, 0)])
        proc.wait.assert_called_once_with(timeout=2)

    @patch('emulator.os.killpg', side_effect=PermissionError())
    def test_denied_signal_reports_incomplete_cleanup(self, killpg):
        self.assertFalse(emulator.stop_group(Mock(pid=102)))
        killpg.assert_called_once_with(102, signal.SIGTERM)

    @patch('emulator.time.monotonic', side_effect=[0, 1, 9])
    @patch('emulator.time.sleep')
    @patch('emulator.os.killpg', side_effect=[None, PermissionError()])
    def test_unconfirmed_group_is_not_signalled_again(self, killpg, sleep, clock):
        self.assertFalse(emulator.stop_group(Mock(pid=103)))
        self.assertEqual(killpg.call_args_list, [call(103, signal.SIGTERM), call(103, 0)])


if __name__ == '__main__':
    unittest.main()
