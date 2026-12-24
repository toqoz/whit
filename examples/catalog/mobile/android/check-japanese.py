"""Convert Japanese text with Gboard while another screen changes the note.

Run only on a dedicated emulator with a Google APIs image and Catalog installed.
"""
import re
import subprocess
import time
from xml.etree import ElementTree

PACKAGE = "dev.whit.catalog"
dumped = ""


def adb(*args, timeout=60):
    return subprocess.run(["adb", *map(str, args)], text=True, timeout=timeout, capture_output=True).stdout.strip()


def shell(*args):
    return adb("shell", *args)


def wait(what, ready, seconds=120):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = ready()
        if found:
            return found
        time.sleep(0.5)
    print("DUMP", dumped, shell("cat", "/sdcard/w.xml")[:3000])
    print("FOCUS", [l.strip() for l in shell("dumpsys", "window").splitlines() if "mCurrentFocus" in l])
    print("LOG", *log(), sep="\n  ")
    print(adb("logcat", "-d", "-b", "crash")[-3000:])
    raise RuntimeError(f"Timed out waiting for {what}")


def log():
    lines = adb("logcat", "-d", "-v", "raw", "-s", "NoteField:I").splitlines()
    return [l for l in lines if re.match(r"\d+ ", l)]


def nodes():
    global dumped
    dumped = shell("uiautomator", "dump", "--windows", "/sdcard/w.xml")
    try:
        return list(ElementTree.fromstring(shell("cat", "/sdcard/w.xml")).iter("node"))
    except ElementTree.ParseError:
        return []


def wait_ui():
    # Android draws the launcher some time after it reports a boot.
    wait("the launcher", lambda: "auncher" in shell("dumpsys", "window", "displays"), 180)
    time.sleep(10)


def explore(field):
    adb("logcat", "-c")
    shell("am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--es", "note", field, "--es", "after", "とうきょう")
    title = wait("the field", lambda: next((n for n in nodes() if n.get("resource-id") == "note-title"), None))
    left, top, right, bottom = map(int, re.findall(r"\d+", title.get("bounds")))
    shell("input", "tap", (left + right) // 2, (top + bottom) // 2)
    time.sleep(8)
    print("IME", [l.strip() for l in shell("dumpsys", "input_method").splitlines()
                  if re.search(r"mInputShown|mCurMethodId|mCurFocusedWindow|mSelectedMethodId|mCurrentSubtype|mImeWindowVis", l)])
    print("FOCUS", [l.strip() for l in shell("dumpsys", "window").splitlines() if "mCurrentFocus" in l])
    print("KEYS", [(n.get("content-desc") or n.get("text"), n.get("bounds")) for n in nodes()
                   if n.get("package") != PACKAGE and (n.get("content-desc") or n.get("text"))])
    for key in "TOUKYOU":
        shell("input", "keyevent", "KEYCODE_" + key)
        time.sleep(0.3)
    time.sleep(5)
    print(f"LOG {field} converting", *log(), sep="\n  ")
    print("KEYS", [(n.get("content-desc") or n.get("text"), n.get("bounds")) for n in nodes()
                   if n.get("package") != PACKAGE and (n.get("content-desc") or n.get("text"))])
    shell("input", "keyevent", "KEYCODE_ENTER")
    time.sleep(3)
    print(f"LOG {field} confirmed", *log(), sep="\n  ")


adb("root")
adb("wait-for-device")
time.sleep(3)
shell("setprop", "persist.sys.locale", "ja-JP")
shell("setprop", "sys.boot_completed", "0")
shell("stop")
shell("start")
wait("Android", lambda: shell("getprop", "sys.boot_completed") == "1", 240)
wait_ui()
shell("input", "keyevent", "KEYCODE_WAKEUP")
shell("wm", "dismiss-keyguard")
shell("settings", "put", "secure", "show_ime_with_hard_keyboard", "1")
print(shell("ime", "list", "-s"), shell("settings", "get", "secure", "default_input_method"), shell("getprop", "persist.sys.locale"))
for field in ("bound", "based"):
    explore(field)
