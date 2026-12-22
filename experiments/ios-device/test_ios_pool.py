"""Ownership and device state checks for iOS startup comparisons."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch
import uuid

import ios_pool


class PoolTest(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.pool = Path(root.name)
        self.seed = self.pool/'seed.json'
        self.udid = str(uuid.uuid4()).upper()
        self.runtime = 'iOS'
        with patch('ios_pool.sim', return_value=self.udid) as sim:
            self.assertEqual(ios_pool.acquire(self.pool, 'seed', self.runtime), self.udid)
            self.item = dict(udid=self.udid, name=sim.call_args.args[1], state='Shutdown')

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_persistent_seed_has_a_distinct_owned_name(self, listing, sim):
        other = self.pool/'persistent'
        other.mkdir()
        sim.return_value = self.udid
        with self.assertRaises(ValueError):
            ios_pool.acquire(other, 'seed', self.runtime, prefix='Whit')
        sim.assert_not_called()
        ios_pool.acquire(other, 'seed', self.runtime, prefix='Whit Stories')
        name = sim.call_args.args[1]
        self.assertRegex(name, r'^Whit Stories [0-9a-f]{32}$')
        listing.return_value = {self.runtime: [dict(self.item, name=name)]}
        self.assertEqual(ios_pool.inspect(other/'seed.json', self.runtime), (self.udid, 'Shutdown'))

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_reboot_clone_and_final_removal(self, listing, sim):
        listing.return_value = {self.runtime: [self.item]}
        cleanup = self.pool/'cleanup.json'
        with self.assertRaises(RuntimeError):
            ios_pool.stopped(self.pool, self.pool, self.udid, False)
        self.assertFalse(json.loads(cleanup.read_text())['ok'])
        for _ in range(2):
            ios_pool.stopped(self.pool, self.pool, self.udid, True)
            self.assertTrue(json.loads(cleanup.read_text())['ok'])
            self.assertEqual(ios_pool.acquire(self.pool, 'warm', self.runtime), self.udid)
        sim.assert_not_called()
        sim.return_value = str(uuid.uuid4()).upper()
        self.assertEqual(ios_pool.acquire(self.pool, 'clone', self.runtime), sim.return_value)
        self.assertEqual(sim.call_args.args[:2], ('clone', self.udid))
        listing.side_effect = [{self.runtime: [self.item]}, {self.runtime: []}]
        ios_pool.delete(self.seed)
        sim.assert_called_with('delete', self.udid)

    @patch('ios_pool.listing')
    def test_only_resume_the_retained_container_once(self, listing):
        listing.return_value = {self.runtime: [self.item]}
        docs = self.pool/'Documents'
        other = self.pool/'Other'
        for path in (docs, other):
            path.mkdir()
            (path/'guest.csv').write_text('old')
        (docs/'unrelated').touch()
        ios_pool.stopped(self.pool, self.pool, self.udid, False, docs)
        self.assertFalse((docs/'guest.csv').exists())
        for udid, directory in ((self.udid, other), (str(uuid.uuid4()), docs)):
            with self.assertRaises(RuntimeError):
                ios_pool.resume(self.pool, udid, directory)
        self.assertTrue((other/'guest.csv').exists())
        self.assertEqual(ios_pool.resume(self.pool, self.udid, docs), docs)
        self.assertTrue((docs/'unrelated').exists())
        with self.assertRaises(FileNotFoundError):
            ios_pool.resume(self.pool, self.udid, docs)

    @patch('ios_pool.listing')
    def test_direct_boot_rejects_replaced_directory_at_same_path(self, listing):
        listing.return_value = {self.runtime: [self.item]}
        docs = self.pool/'Documents'
        docs.mkdir()
        ios_pool.stopped(self.pool, self.pool, self.udid, False, docs)
        docs.rename(self.pool/'old')
        docs.mkdir()
        (docs/'session.txt').touch()
        with self.assertRaises(RuntimeError):
            ios_pool.resume(self.pool, self.udid)
        self.assertTrue((docs/'session.txt').exists())

    @patch('ios_pool.listing')
    def test_retention_requires_verified_shutdown(self, listing):
        listing.return_value = {self.runtime: [dict(self.item, state='Booted')]}
        with self.assertRaises(RuntimeError):
            ios_pool.stopped(self.pool, self.pool, self.udid, False, self.pool)
        self.assertFalse((self.pool/'retained.json').exists())
        with self.assertRaises(RuntimeError):
            ios_pool.acquire(self.pool, 'prepared', self.runtime)

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_hot_trial_retains_only_the_booted_seed(self, listing, sim):
        listing.return_value = {self.runtime: [self.item]}
        docs = self.pool/'Documents'
        docs.mkdir()
        (docs/'session.txt').touch()
        with self.assertRaises(RuntimeError):
            ios_pool.acquire(self.pool, 'hot', self.runtime)
        with self.assertRaises(RuntimeError):
            ios_pool.stopped(self.pool, self.pool, self.udid, False, docs, booted=True)
        self.item['state'] = 'Booted'
        with self.assertRaises(RuntimeError):
            ios_pool.stopped(self.pool, self.pool, self.udid, True, booted=True)
        with self.assertRaises(RuntimeError):
            ios_pool.stopped(self.pool, self.pool, str(uuid.uuid4()), False, docs, booted=True)
        self.assertTrue((docs/'session.txt').exists())
        self.assertFalse((self.pool/'retained.json').exists())
        ios_pool.stopped(self.pool, self.pool, self.udid, False, docs, booted=True)
        self.assertFalse((docs/'session.txt').exists())
        self.assertEqual(json.loads((self.pool/'cleanup.json').read_text()),
                         dict(udid=self.udid, state='Booted', retained=True, uninstalled=False, ok=True))
        self.assertEqual(ios_pool.acquire(self.pool, 'hot', self.runtime), self.udid)
        self.assertEqual(ios_pool.resume(self.pool, self.udid, docs), docs)
        sim.assert_not_called()

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_delete_after_interrupted_hot_trial(self, listing, sim):
        self.item['state'] = 'Booted'
        listing.side_effect = [{self.runtime: [self.item]}, {self.runtime: []}]
        ios_pool.delete(self.seed)
        self.assertEqual(sim.call_args_list, [call('shutdown', self.udid), call('delete', self.udid)])

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_hot_cleanup_confirms_lost_replies_before_continuing(self, listing, sim):
        live = {self.runtime: [dict(self.item, state='Booted')]}
        listing.side_effect = [live, live, live, {self.runtime: [self.item]}, {self.runtime: []}]
        sim.side_effect = subprocess.CalledProcessError(53, 'simctl')
        with self.assertRaises(subprocess.CalledProcessError):
            ios_pool.delete(self.seed)
        sim.assert_called_once_with('shutdown', self.udid)
        sim.reset_mock()
        ios_pool.delete(self.seed)
        self.assertEqual(sim.call_args_list, [call('shutdown', self.udid), call('delete', self.udid)])

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    @patch('ios_pool.time.sleep')
    def test_retry_unavailable_inventory_but_require_confirmation(self, sleep, listing, sim):
        listing.side_effect = [None, {}, {self.runtime: [self.item]}, None, {}, None]
        ios_pool.stopped(self.pool, self.pool, self.udid, True)
        with self.assertRaises(RuntimeError):
            ios_pool.delete(self.seed)
        sim.assert_not_called()
        self.assertEqual(listing.call_count, 6)

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_lost_clone_reply_is_recovered_only_for_deletion(self, listing, sim):
        clone = str(uuid.uuid4()).upper()
        entries = [self.item]
        listing.return_value = {self.runtime: entries}

        def command(*args):
            if args[0] == 'clone':
                entries.append(dict(name=args[2], udid=clone, state='Shutdown',
                                    deviceTypeIdentifier=ios_pool.DEVICE))
                raise subprocess.CalledProcessError(53, args)
            self.assertEqual(args, ('delete', clone))
            entries.pop()

        sim.side_effect = command
        with self.assertRaises(subprocess.CalledProcessError):
            ios_pool.acquire(self.pool, 'clone', self.runtime)
        ios_pool.delete(self.pool/'clone.json')
        self.assertEqual(entries, [self.item])
        self.assertEqual(sim.call_count, 2)

    @patch('ios_pool.sim')
    @patch('ios_pool.listing')
    def test_never_adopt_or_delete_a_renamed_device(self, listing, sim):
        listing.return_value = {self.runtime: [dict(self.item, name='personal', state='Booted')]}
        with self.assertRaises(RuntimeError):
            ios_pool.acquire(self.pool, 'warm', self.runtime)
        with self.assertRaises(RuntimeError):
            ios_pool.acquire(self.pool, 'hot', self.runtime)
        with self.assertRaises(RuntimeError):
            ios_pool.delete(self.seed)
        listing.return_value = {self.runtime: [dict(self.item, state='Booted')]}
        with self.assertRaises(RuntimeError):
            ios_pool.acquire(self.pool, 'warm', self.runtime)
        sim.assert_not_called()
