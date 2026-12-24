"""Run adb for the emulator checks, over the drops of its connection."""
import re
import subprocess

# These only read, so they may run again after a drop cut them short.
READS = {"cat", "dumpsys", "logcat", "pidof", "screencap", "uiautomator"}


def adb(*args, text=True, timeout=35):
    """Return the output. adb loses a busy CI emulator now and then. Wait for it and ask again, but repeat a command that acts on the
    device only when adb refused it before it ran."""
    command = ["adb", *map(str, args)]
    for attempt in range(5):
        run = subprocess.run(command, capture_output=True, text=text, timeout=timeout)
        error = run.stderr if text else run.stderr.decode(errors="replace")
        refused = re.search(r"device offline|device '.*' not found|no devices/emulators found", error)
        cut = run.returncode == 255 and READS.intersection(args[:2])
        if run.returncode == 0 or attempt == 4 or not (refused or cut):
            break
        print(f"adb lost the emulator at {args}: {error.strip()}", flush=True)
        subprocess.run(["adb", "wait-for-device"], timeout=60, check=True)
    if run.returncode:
        raise RuntimeError(f"{command} exited with {run.returncode}: {error} {run.stdout[-2000:]}")
    return run.stdout.strip() if text else run.stdout


def shell(*args):
    return adb("shell", *args)


def keyboard_shown():
    return "mInputShown=true" in shell("dumpsys", "input_method")
