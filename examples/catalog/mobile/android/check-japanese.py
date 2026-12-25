"""Convert Japanese text with Gboard while another screen changes the note.

Run only on a dedicated emulator with a Google APIs image and Catalog installed.
"""
import re
import subprocess
import time
from xml.etree import ElementTree

PACKAGE = "dev.whit.catalog"
GBOARD = "com.google.android.inputmethod.latin"
READING = "とうきょう"


def adb(*args):
    return subprocess.run(["adb", *map(str, args)], text=True, timeout=60, capture_output=True).stdout.strip()


def shell(*args):
    return adb("shell", *args)


def events():
    lines = adb("logcat", "-d", "-v", "raw", "-s", "NoteField:I").splitlines()
    return [line for line in lines if not line.startswith("-----")]


def wait(what, ready, seconds=120):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = ready()
        if found is not None and found is not False:
            return found
        time.sleep(0.5)
    focus = [line.strip() for line in shell("dumpsys", "window").splitlines() if "mCurrentFocus" in line]
    raise RuntimeError(f"Timed out waiting for {what}. {focus} {events()} {adb('logcat', '-d', '-b', 'crash')[-2000:]}")


def title():
    shell("uiautomator", "dump", "/sdcard/whit-note.xml")
    try:
        screen = ElementTree.fromstring(shell("cat", "/sdcard/whit-note.xml"))
    except ElementTree.ParseError:
        return None
    return next((node for node in screen.iter("node") if node.get("resource-id") == "note-title"), None)


def open_field(field, step):
    """Start the demo afresh and open the keyboard in its field."""
    adb("logcat", "-c")
    shell("am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--es", "note", field,
          "--es", "after", READING, "--es", "step", step)
    left, top, right, bottom = map(int, re.findall(r"\d+", wait("the field", title).get("bounds")))
    shell("input", "tap", (left + right) // 2, (top + bottom) // 2)
    wait("the keyboard", lambda: "mInputShown=true" in shell("dumpsys", "input_method"))
    time.sleep(3)


def use_japanese():
    """Give Gboard the Japanese language and wait until it converts to kana.

    The device keeps its language. Changing that needs a restart, which often
    leaves the system UI of a slow emulator unresponsive.
    """
    service = GBOARD + "/com.android.inputmethod.latin.LatinIME"
    for _ in range(10):
        # Gboard picks its keyboards from the language it first starts with.
        # It does not always see this one in time, so start over until it does.
        shell("pm", "disable-user", "--user", "0", GBOARD)
        shell("pm", "clear", GBOARD)
        shell("cmd", "locale", "set-app-locales", GBOARD, "--locales", "ja-JP")
        shell("pm", "enable", GBOARD)
        shell("ime", "enable", service)
        shell("ime", "set", service)
        open_field("bound", "late")
        for _ in range(5):
            shell("input", "keyevent", "KEYCODE_A")
            time.sleep(2)
            if any("あ" in e for e in events()):
                return
    raise RuntimeError(f"Gboard stayed in another language. {events()}")


def convert(field, step):
    """Type the reading, leave it unconfirmed and wait for the demo's step."""
    open_field(field, step)
    # Gboard converts these keys to kana and keeps them unconfirmed.
    for key in "TOUKYOU":
        shell("input", "keyevent", "KEYCODE_" + key)
        time.sleep(0.2)
    wait("the step", lambda: any(e.startswith("done") for e in events()), 30)
    print(f"{field}, {step}", *events()[-8:], sep="\n  ", flush=True)
    assert f"typed {READING}" in events(), events()
    text = events()[-1].removeprefix("done ")
    assert title().get("text") == text, (title().get("text"), events())
    return text


# A slow emulator can show that its system UI is not responding, which would
# cover the field.
shell("settings", "put", "global", "hide_error_dialogs", "1")
shell("input", "keyevent", "KEYCODE_WAKEUP")
shell("wm", "dismiss-keyguard")
use_japanese()

# Compose draws the change while the conversion is open. That ends the
# conversion, so confirming it later cannot replace the change.
assert convert("edited", "late") == "Outside"
shell("input", "keyevent", "KEYCODE_ENTER")
time.sleep(2)
assert title().get("text").strip() == "Outside", title().get("text")

# Before that drawing, a plain binding loses the change.
assert convert("bound", "early") == "東京"
assert convert("edited", "early") == "Outside"

# Refused without a change to the text. The field must take the next input.
# Compose puts the old text back but leaves the cursor where the refused
# text ended, so the input can land before the end.
assert "都" in convert("edited", "busy"), events()
print("Japanese input passed")
