"""Report Compose frame-clock intervals on a dedicated API 35 emulator."""
import re
import subprocess
import time

PACKAGE = "dev.whit.catalog"


def adb(*args):
    return subprocess.check_output(["adb", *args], text=True, timeout=30).strip()


if __name__ == "__main__":
    adb("shell", "am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--ez", "canvasTiming", "true")
    pid = adb("shell", "pidof", PACKAGE)
    if not pid.isdigit():
        raise RuntimeError("Canvas timing activity did not start")
    missing = {(str(n), order) for n in (0, 1, 16, 64, 256)
               for order in ("grouped", "interleaved") if n or order == "grouped"}
    print("Debug emulator, 256 draws, 12 warmup + 100 measured intervals per case")
    deadline = time.monotonic() + 120
    while missing:
        rows = adb("logcat", "-d", "-v", "raw", "--pid=" + pid, "WhitCanvasTiming:I", "*:S")
        for row in rows.splitlines():
            key = re.match(r"slots=(\d+) order=(\w+) ", row)
            if key and key.groups() in missing:
                print(row, flush=True)
                missing.remove(key.groups())
        if missing:
            if time.monotonic() > deadline or adb("shell", "pidof", PACKAGE) != pid:
                raise RuntimeError(f"Missing timing samples for {sorted(missing)}")
            time.sleep(1)
