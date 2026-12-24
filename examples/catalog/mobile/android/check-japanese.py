"""Convert Japanese text with Gboard while another screen changes the note.

Run only on a dedicated emulator with a Google APIs image and Catalog installed.
"""
import re
import subprocess
import time
from xml.etree import ElementTree

PACKAGE = "dev.whit.catalog"
READING = "とうきょう"


def adb(*args):
    return subprocess.run(["adb", *map(str, args)], text=True, timeout=60, capture_output=True).stdout.strip()


def shell(*args):
    return adb("shell", *args)


def log():
    lines = adb("logcat", "-d", "-v", "raw", "-s", "NoteField:I").splitlines()
    return [tuple(line.split(" ", 1)) for line in lines if re.match(r"\d+ ", line)]


def events():
    return [event for _, event in log()]


def wait(what, ready, seconds=120):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = ready()
        if found is not None and found is not False:
            return found
        time.sleep(0.5)
    focus = [line.strip() for line in shell("dumpsys", "window").splitlines() if "mCurrentFocus" in line]
    raise RuntimeError(f"Timed out waiting for {what}. {focus} {log()} {adb('logcat', '-d', '-b', 'crash')[-2000:]}")


def title():
    shell("uiautomator", "dump", "/sdcard/whit-note.xml")
    try:
        screen = ElementTree.fromstring(shell("cat", "/sdcard/whit-note.xml"))
    except ElementTree.ParseError:
        return None
    return next((node for node in screen.iter("node") if node.get("resource-id") == "note-title"), None)


def convert(field, early=False):
    """Type the reading, leave it unconfirmed and wait for the other screen."""
    adb("logcat", "-c")
    shell("am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--es", "note", field,
          "--es", "after", READING, "--ez", "early", str(early).lower())
    left, top, right, bottom = map(int, re.findall(r"\d+", wait("the field", title).get("bounds")))
    shell("input", "tap", (left + right) // 2, (top + bottom) // 2)
    wait("the keyboard", lambda: "mInputShown=true" in shell("dumpsys", "input_method"))
    time.sleep(3)
    # Gboard converts these keys to kana and keeps them unconfirmed.
    for key in "TOUKYOU":
        shell("input", "keyevent", "KEYCODE_" + key)
        time.sleep(0.2)
    wait("the change", lambda: "changed" in events(), 30)
    time.sleep(3)
    assert f"typed {READING} saved {READING}" in events(), log()


def report(name):
    print(name, *(" ".join(line) for line in log()[-8:]), sep="\n  ", flush=True)


adb("root")
adb("wait-for-device")
time.sleep(3)
# Gboard follows the system language, so this gives it a Japanese keyboard.
shell("setprop", "persist.sys.locale", "ja-JP")
shell("setprop", "sys.boot_completed", "0")
shell("stop")
shell("start")
wait("Android", lambda: shell("getprop", "sys.boot_completed") == "1", 240)
wait("the launcher", lambda: "auncher" in shell("dumpsys", "window", "displays"), 180)
time.sleep(10)
shell("input", "keyevent", "KEYCODE_WAKEUP")
shell("wm", "dismiss-keyguard")

# Compose redraws the field while the conversion is open. That ends the
# conversion, so confirming it later cannot replace the other change.
for field in ("bound", "based"):
    convert(field)
    steps = events()
    assert "drawn Outside" in steps[steps.index("changed"):], log()
    shell("input", "keyevent", "KEYCODE_ENTER")
    time.sleep(2)
    report(f"{field}, confirmed after the redraw")
    assert title().get("text") == "Outside", title().get("text")
    assert not [e for e in events()[len(steps):] if e.startswith("typed") and e != "typed Outside saved Outside"], log()

# Before that redraw, a bound field replaces the change. This is the gap
# query/README.md describes. A field that passes its own text keeps it.
for field, saved in (("bound", "東京"), ("based", "Outside")):
    convert(field, early=True)
    report(f"{field}, confirmed before the redraw")
    steps = events()[events().index("early"):]
    assert steps[1] == f"typed 東京 saved {saved}", log()
    assert title().get("text") == saved, title().get("text")
print("Japanese input passed")
