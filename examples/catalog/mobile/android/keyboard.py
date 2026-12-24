"""Whether the soft keyboard is up, for the emulator checks."""
import subprocess
import time


def keyboard_shown():
    # On a busy emulator this dump sometimes exits with 255, and the next
    # one works.
    for _ in range(5):
        dump = subprocess.run(["adb", "shell", "dumpsys", "input_method"],
                              capture_output=True, text=True, timeout=35)
        if dump.returncode == 0:
            return "mInputShown=true" in dump.stdout
        time.sleep(1)
    raise RuntimeError(f"dumpsys input_method exited with {dump.returncode}: {dump.stderr} {dump.stdout[-2000:]}")
