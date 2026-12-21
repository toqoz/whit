"""Compare disposable and reused Stories devices inside one smoke test."""
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile


TRIALS = {
    'ios': ('seed', 'warm', 'warm', 'clone'),
    'android': ('cold', 'parallel', 'seed', 'warm', 'warm', 'prepared', 'prepared'),
}


def compare(name, env, session):
    # The pool lives only for this call. No lookup by name in the user's
    # Simulators or AVDs, and no snapshot is carried between invocations.
    status = 1
    def interrupt(sig, frame):
        raise SystemExit(128 + sig)

    with tempfile.TemporaryDirectory(prefix='whit-startup-') as tmp:
        pool = Path(tmp).resolve()
        signals = signal.SIGTERM, signal.SIGHUP, signal.SIGINT
        previous = {s: signal.signal(s, interrupt) for s in signals}
        try:
            for i, trial in enumerate(TRIALS[name], 1):
                child = dict(env, WHIT_STORIES_POOL=str(pool), WHIT_STORIES_TRIAL=trial)
                label = f'{name}-{i}-{trial}'
                if env.get('WHIT_STORIES_SCREENS'):
                    child['WHIT_STORIES_SCREENS'] = str(Path(env['WHIT_STORIES_SCREENS']) / label)
                print(f'[startup] Starting {label}', flush=True)
                times = {}
                status = session(None, [name], child, True, timings=times)
                if (not {'boot_start', 'boot_end', 'ready', 'frame', 'press'} <= times.keys()
                        or (trial == 'prepared' and 'built' in times)):
                    print('[startup] Missing startup evidence', file=sys.stderr)
                    status = status or 1
                else:
                    times['boot'] = round(times['boot_end'] - times['boot_start'], 3)
                print('[startup]', json.dumps(dict(trial=label, seconds=times, ok=status == 0)), flush=True)
                if status:
                    break
        finally:
            for s in signals:
                signal.signal(s, signal.SIG_IGN)
            try:
                if name == 'ios':
                    helper = Path(__file__).with_name('ios-device') / 'ios_pool.py'
                    result = subprocess.run([sys.executable, helper, 'delete', pool], env=env)
                    if result.returncode:
                        status = status or 1
            finally:
                for s, handler in previous.items():
                    signal.signal(s, handler)
    print(f'[startup] Removed temporary {name} benchmark directory', flush=True)
    return status
