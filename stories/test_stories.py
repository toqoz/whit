"""Exercise viewer discovery and teardown with controllable launcher processes."""
from http.client import HTTPConnection
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from urllib.parse import urlsplit

from stories import manifest

HERE = Path(__file__).resolve().parent


class ViewerTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        helper = self.root / 'launcher.py'
        helper.write_text("""
from pathlib import Path
import os, signal, sys, time
name = sys.argv[1]
root = Path(__file__).parent
def stop(*_):
    (root / (name + '.stopped')).touch()
    sys.exit()
signal.signal(signal.SIGTERM, stop)
(root / (name + '.origin')).write_text(os.environ['WHIT_VIEWER_ORIGIN'])
while not (root / name).exists():
    time.sleep(.01)
if name == 'ios':
    print('Stories [{"id":"button","title":"Button","framework":"SwiftUI","path":"/private"}]')
else:
    print('Stories [{"id":"../button","title":"Button","framework":"Compose"}]')
print('http://127.0.0.1:4444/' + ('a' if name == 'ios' else 'b') * 32 + '/', flush=True)
while not (root / (name + '.end')).exists():
    time.sleep(.01)
""")
        self.proc = subprocess.Popen([
            sys.executable, '-c',
            'import stories,sys; sys.exit(stories.main({p: [sys.executable, sys.argv[1], p] '
            'for p in stories.PLATFORMS}))', helper,
        ], cwd=HERE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.close)
        self.url = urlsplit(self.proc.stdout.readline().strip())
        self.assertEqual('127.0.0.1', self.url.hostname)

    def close(self):
        if self.proc.poll() is None:
            self.proc.terminate()
        self.proc.communicate(timeout=5)

    def get(self, path, status=200, **headers):
        conn = HTTPConnection(self.url.netloc, timeout=2)
        try:
            conn.request('GET', path, headers=headers)
            response = conn.getresponse()
            self.assertEqual(status, response.status)
            self.assertEqual('no-store', response.getheader('Cache-Control'))
            return response.read()
        finally:
            conn.close()

    def sessions(self, ios=None, android=None):
        start = time.monotonic()
        while True:
            data = json.loads(self.get(self.url.path + 'sessions'))
            expected = dict(ios=ios, android=android)
            if data == expected:
                return
            if time.monotonic() - start > 4:
                self.fail(f'Expected {expected}, received {data}')
            time.sleep(.02)

    def test_independent_discovery_and_failure(self):
        self.sessions()
        self.get('/sessions', 404)
        self.get(self.url.path + 'sessions', 403, Host='example.invalid')
        self.assertIn(b'Whit Stories', self.get(self.url.path))
        self.assertIn(b'WebSocket', self.get(self.url.path + 'app.js'))
        a = 'ws://127.0.0.1:4444/' + 'a'*32 + '/live'
        b = 'ws://127.0.0.1:4444/' + 'b'*32 + '/live'
        (self.root / 'android').touch()
        self.sessions(android=b)
        (self.root / 'ios').touch()
        self.sessions(a, b)
        # Only known fields of a valid list reach the page.
        self.assertEqual(json.loads(self.get(self.url.path + 'stories')), dict(
            ios=[dict(id='button', title='Button', framework='SwiftUI')], android=[]))
        for name in ('ios', 'android'):
            self.assertEqual('http://' + self.url.netloc, (self.root / (name + '.origin')).read_text())
        (self.root / 'ios.end').touch()
        self.sessions(False, b)
        (self.root / 'android.end').touch()
        out, err = self.proc.communicate(timeout=5)
        self.assertEqual(1, self.proc.returncode)
        self.assertNotIn('a'*32, out + err)
        self.assertNotIn('b'*32, out + err)
        self.assertIn('[android] Ignoring the story list', err)
        self.assertNotIn('/private', out + err)

    def test_interrupt_with_one_device_still_starting(self):
        for name in ('android', 'ios'):
            for _ in range(200):
                if (self.root / (name + '.origin')).exists():
                    break
                time.sleep(.01)
        (self.root / 'ios').touch()
        self.sessions('ws://127.0.0.1:4444/' + 'a'*32 + '/live')
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(130, self.proc.wait(timeout=5))
        for name in ('android', 'ios'):
            self.assertTrue((self.root / (name + '.stopped')).is_file())


class ManifestTest(unittest.TestCase):
    def test_rejects_malformed_or_ambiguous_lists(self):
        story = dict(id='text-field', title='Text field', framework='SwiftUI')
        self.assertEqual(manifest(json.dumps([story])), [story])
        for bad in ([story, story], [dict(story, id='A')], [dict(story, id='a\n')], [dict(story, title='')],
                    [dict(story, title='x' * 49)], [dict(story, framework=None)], dict(story), ['button']):
            with self.subTest(bad=bad), self.assertRaises((ValueError, TypeError)):
                manifest(json.dumps(bad))


if __name__ == '__main__':
    unittest.main()
