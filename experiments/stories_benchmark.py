"""Compare disposable and reused Stories devices inside one smoke test."""
import json
from pathlib import Path
import signal
from statistics import mean
import subprocess
import sys
import tempfile


TRIALS = {
    # Reverse the order in the second half to balance later boots.
    'ios': ('seed', 'warm', 'prepared', 'direct', 'direct', 'prepared', 'warm', 'clone'),
    'android': ('cold', 'parallel', 'seed', 'warm', 'warm', 'prepared', 'prepared'),
}


def complete(name, trial, times):
    if not {'boot_start', 'boot_end', 'ready', 'frame', 'press'} <= times.keys():
        return False
    if name == 'android':
        return trial not in ('prepared', 'apksim') or 'built' not in times
    if 'launched' not in times or ('container' in times) != (trial != 'direct'):
        return False
    expected = 'reused' if trial in ('prepared', 'direct') else 'installed'
    return (times.keys() & {'reused', 'installed'}) == {expected}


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
            apksim = name == 'android' and env.get('WHIT_STORIES_APKSIM') == '1'
            trials = ('apksim',) * 3 if apksim else TRIALS[name]
            presses = {'warm': [], 'prepared': [], 'direct': []}
            for i, trial in enumerate(trials, 1):
                child = dict(env, WHIT_STORIES_POOL=str(pool), WHIT_STORIES_TRIAL=trial)
                if name == 'ios':
                    keep = i < len(trials) and trials[i] in ('prepared', 'direct')
                    child['WHIT_STORIES_KEEP_APP'] = '1' if keep else '0'
                label = f'{name}-{i}-{trial}'
                if env.get('WHIT_STORIES_SCREENS'):
                    child['WHIT_STORIES_SCREENS'] = str(Path(env['WHIT_STORIES_SCREENS']) / label)
                print(f'[startup] Starting {label}', flush=True)
                times = {}
                status = session(None, [name], child, True, timings=times)
                if not complete(name, trial, times):
                    print(f'[startup] Missing or inconsistent startup evidence for {label}', file=sys.stderr)
                    status = status or 1
                else:
                    times['boot'] = round(times['boot_end'] - times['boot_start'], 3)
                print('[startup]', json.dumps(dict(trial=label, seconds=times, ok=status == 0)), flush=True)
                if status:
                    break
                if name == 'ios' and trial in presses:
                    presses[trial].append(times['press'])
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
    if not status and name == 'ios':
        install = mean(presses['warm'])
        reuse = mean(presses['prepared'])
        direct = mean(presses['direct'])
        print(f'[startup] iOS mean first press (2 runs each): reinstall {install:.2f}s, '
              f'reuse {reuse:.2f}s, direct {direct:.2f}s', flush=True)
    return status
