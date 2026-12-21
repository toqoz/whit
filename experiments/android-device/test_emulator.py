"""Exercise teardown without an SDK, emulator or signals to real processes."""
import signal
import unittest
from unittest.mock import Mock, call, patch

import emulator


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
