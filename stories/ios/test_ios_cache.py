"""Persistence must never authorize a different or running Simulator."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch, call
import uuid

import ios_cache
import ios_pool


class CacheTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.pool = Path(tmp.name)
        self.udid = str(uuid.uuid4()).upper()
        with patch('ios_pool.sim', return_value=self.udid):
            ios_cache.select(self.pool, 'ios1')
        self.seed = self.pool/'seed.json'
        self.device = dict(udid=self.udid, state='Shutdown', name=json.loads(self.seed.read_text())['name'])

    def test_lock_excludes_second_session_and_clean(self):
        with patch.dict(os.environ, WHIT_STORIES_IOS_CACHE=str(self.pool)):
            with ios_cache.locked(), self.assertRaisesRegex(RuntimeError, 'in use'):
                ios_cache.main('clean')
            with ios_cache.locked() as root:
                self.assertEqual(root, self.pool/'whit-stories-ios')
        self.assertTrue(self.seed.exists())

    def test_clean_leaves_files_in_the_supplied_parent_alone(self):
        for name in ('fixture.json', 'fixture.tmp', 'lock'):
            (self.pool/name).write_text('unrelated')
        with patch.dict(os.environ, WHIT_STORIES_IOS_CACHE=str(self.pool)):
            ios_cache.main('clean')
        for name in ('fixture.json', 'fixture.tmp', 'lock'):
            self.assertEqual((self.pool/name).read_text(), 'unrelated')
        self.assertTrue(self.seed.exists())

    @patch('ios_pool.sim')
    @patch('ios_pool.inventory')
    def test_lost_create_and_inventory_recover_after_service_restarts(self, inventory, sim):
        other = self.pool/'other'
        other.mkdir()
        inventory.side_effect = RuntimeError('Service disconnected')
        sim.side_effect = subprocess.CalledProcessError(53, 'simctl')
        with self.assertRaisesRegex(RuntimeError, 'disconnected'):
            ios_cache.select(other, 'ios1')
        name = sim.call_args.args[1]
        record = other/'seed.json'
        self.assertIsNone(json.loads(record.read_text())['udid'])
        found = {'ios1': [dict(self.device, name=name, deviceTypeIdentifier=ios_pool.DEVICE)]}
        inventory.side_effect = [found, found, {'ios1': []}]
        sim.side_effect = None
        ios_cache.select(other)
        self.assertFalse(record.exists())
        sim.assert_called_with('delete', self.udid)
        self.assertEqual(sim.call_count, 2)

    @patch('ios_pool.sim')
    @patch('ios_pool.inventory')
    def test_neither_clean_nor_launch_touches_a_mismatched_or_running_phone(self, inventory, sim):
        for devices in ({'ios1': [dict(self.device, state='Booted')]},
                        {'ios1': [dict(self.device, name='My iPhone')]},
                        {'ios1': [dict(self.device, deviceTypeIdentifier='another model')]},
                        {'ios2': [self.device]}):
            inventory.return_value = devices
            for runtime in (None, 'ios1'):
                with self.subTest(devices=devices, runtime=runtime), self.assertRaises(RuntimeError):
                    ios_cache.select(self.pool, runtime)
                sim.assert_not_called()
                self.assertTrue(self.seed.exists())

    @patch('ios_pool.sim')
    @patch('ios_pool.inventory')
    def test_runtime_change_requires_confirmed_removal(self, inventory, sim):
        inventory.return_value = {'ios1': [self.device]}
        with self.assertRaises(RuntimeError):
            ios_cache.select(self.pool, 'ios2')
        sim.assert_called_once_with('delete', self.udid)
        self.assertTrue(self.seed.exists())
        sim.reset_mock()
        new = sim.return_value = str(uuid.uuid4()).upper()
        inventory.side_effect = [{'ios1': [self.device]}, {'ios1': []}]
        self.assertEqual(ios_cache.select(self.pool, 'ios2'), new)
        self.assertEqual(sim.call_args_list[0], call('delete', self.udid))
        self.assertEqual(sim.call_args.args[0], 'create')
        self.assertEqual(json.loads(self.seed.read_text())['runtime'], 'ios2')

    @patch('ios_pool.sim')
    @patch('ios_pool.inventory')
    def test_missing_device_is_recreated_without_adopting_another(self, inventory, sim):
        inventory.return_value = {'ios1': [dict(self.device, udid=str(uuid.uuid4()))]}
        sim.return_value = str(uuid.uuid4()).upper()
        self.assertEqual(ios_cache.select(self.pool, 'ios1'), sim.return_value)
        self.assertEqual(sim.call_count, 1)
        self.assertEqual(sim.call_args.args[0], 'create')

    def test_sources_and_toolchain_invalidate_the_app_before_boot(self):
        for name in ('Fixture.m', 'LivePad.h', 'Stories.swift', 'run.sh'):
            (self.pool/name).write_text(name)
        with patch.object(ios_cache, 'HERE', self.pool), patch.dict(os.environ, DEVELOPER_DIR='/Xcode'), \
             patch('ios_pool.inventory', return_value={'ios1': [self.device]}):
            for i, xcode in enumerate(['27.1', '27.1', '27.1', '27.2']):
                out = self.pool/str(i)
                out.mkdir()
                if i == 2:
                    (self.pool/'LivePad.h').write_text('changed')
                ios_cache.acquire(self.pool, out, 'ios1', xcode)
                self.assertEqual((out/'expected.json').exists(), i == 1)
                self.assertFalse((self.pool/'fixture.json').exists())
                (self.pool/'fixture.json').write_text(json.dumps(dict(inputs=(out/'inputs').read_text())))


if __name__ == '__main__':
    unittest.main()
