"""CI smoke test of normal startup and interrupt on a second clean AVD."""
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import sys
import urllib.request

out = Path(sys.argv[1])
tmp = Path(sys.argv[2])
with sp.Popen([sys.executable, 'emulator.py', out, '--', sys.executable, 'launch.py', tmp],
              env=dict(os.environ, TEST_BROWSER='0'), stdout=sp.PIPE, text=True) as launcher:
    try:
        for line in launcher.stdout:
            if line.startswith('http://127.0.0.1:'):
                with urllib.request.urlopen(line.strip(), timeout=5) as page:
                    assert b'Jetpack Compose' in page.read()
                break
        else:
            raise RuntimeError('No preview after second boot')
    finally:
        if launcher.poll() is None:
            launcher.send_signal(signal.SIGINT)
        code = launcher.wait(timeout=45)

assert code == 130, code
cleanup = json.loads((out/'cleanup.json').read_text())
assert cleanup['ok'], cleanup
print('Interrupted interactive preview after first frame', cleanup)
