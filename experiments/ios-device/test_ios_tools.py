"""Test the read-only Simulator probes without touching developer devices."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import ios_tools


class ToolsTest(unittest.TestCase):
    @patch('ios_tools.shutil.which', return_value='/usr/bin/codesign')
    @patch('ios_tools.subprocess.check_output')
    def test_probes_use_selected_xcode_and_latest_available_ios(self, probe, which):
        env = {'DEVELOPER_DIR': '/custom/Xcode.app/Contents/Developer'}
        versions = ['iOS-18-1', 'iOS-27-10', 'iOS-27-2', 'tvOS-28-0', 'iOS-28-0']
        runtimes = [dict(identifier='com.apple.CoreSimulator.SimRuntime.'+v, isAvailable=v != 'iOS-28-0')
                    for v in versions]
        commands = {
            ('xcodebuild', '-version'): 'Xcode 27.3\nBuild version 27C47',
            ('xcrun', '--find', 'clang'): '/path/to/clang',
            ('xcrun', '--sdk', 'macosx', '--show-sdk-version'): '27.2',
            ('xcrun', '--sdk', 'iphonesimulator', '--show-sdk-version'): '27.2',
            ('xcrun', 'simctl', 'list', 'runtimes', '--json'): json.dumps(dict(runtimes=runtimes)),
            ('xcrun', 'simctl', 'list', 'devicetypes', '--json'):
                json.dumps(dict(devicetypes=[dict(identifier=ios_tools.DEVICE)])),
        }
        probe.side_effect = lambda args, **kw: commands[args]
        results = {}
        def report(ok, label, fix):
            results[label] = ok

        ios_tools.check(env, report)
        self.assertTrue(all(results.values()), results)
        self.assertIn('Xcode 27.3', results)
        self.assertIn('iOS runtime 27.10', results)
        self.assertIn('iPhone 17', results)
        self.assertTrue(all(c.kwargs['env'] is env and c.kwargs['timeout'] > 0
                            for c in probe.call_args_list))
        commands[('xcrun', 'simctl', 'list', 'runtimes', '--json')] = '{"runtimes":[]}'
        commands[('xcrun', 'simctl', 'list', 'devicetypes', '--json')] = '{"devicetypes":[]}'
        results.clear()
        ios_tools.check(env, report)
        self.assertFalse(results['iOS runtime'])
        self.assertFalse(results['iPhone 17'])

    @patch('ios_tools.subprocess.check_output')
    def test_cleanup_requires_evidence(self, probe):
        probe.side_effect = ['{"devices":{"iOS":[{"udid":"OWNED"}]}}', '{}', 'invalid JSON',
                             subprocess.TimeoutExpired('xcrun', 15)]
        with tempfile.TemporaryDirectory() as root:
            for _ in range(4):
                self.assertFalse(ios_tools.confirm_delete(root, 'owned', True))
                self.assertFalse(json.loads((Path(root)/'cleanup.json').read_text())['ok'])


if __name__ == '__main__':
    unittest.main()
