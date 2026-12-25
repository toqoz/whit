"""Exercise the composed screen on the API 35 emulator with Catalog installed."""
import re
import struct
import time
from xml.etree import ElementTree

from device import adb, keyboard_shown, shell

PACKAGE = "dev.whit.catalog"
FRONT = "Move stripe behind"
BACK = "Bring stripe forward"


def point(node, x=0.5, y=0.5):
    left, top, right, bottom = map(int, re.findall(r"-?\d+", node.get("bounds")))
    return round(left + x * (right - left)), round(top + y * (bottom - top))


def snapshots():
    deadline = time.monotonic() + 35
    while time.monotonic() < deadline:
        if "dumped" not in shell("uiautomator", "dump", "/sdcard/whit-canvas.xml"):
            continue
        root = ElementTree.fromstring(shell("cat", "/sdcard/whit-canvas.xml"))
        yield [n for n in root.iter("node") if n.get("package") == PACKAGE]


def wait_for(label=None, taps=None, answer=""):
    texts = {}
    for nodes in snapshots():
        texts = {n.get("text", ""): n for n in nodes}
        field = next((n for n in nodes if n.get("class") == "android.widget.EditText"), None)
        if field is None or re.sub(r"\D", "", field.get("text", "")) != answer:
            continue
        if label is None:  # The keyboard can obscure the controls while typing.
            if field.get("focused") == "true":
                return
            continue
        panel = next((n for n in nodes if "Prism panel" in n.get("content-desc", "")), None)
        status = re.search(r"Panel taps: (\d+)\s+Surfaces created: (\d+)", " ".join(texts))
        angle = re.search(r"Angle: (\d+)°", " ".join(texts))
        if (label in texts and panel is not None and status and angle
                and int(status[1]) == taps and int(status[2]) > 0):
            return texts, panel, field, int(status[2]), int(angle[1])
    raise RuntimeError(f"Expected {label}, {taps} taps, answer {answer!r}. Visible: {list(texts)}")


def check_pixels(panel, front, previous=None):
    # Raw Android 15 screencap has four uint32 fields followed by packed rows.
    gold, blue = (255, 207, 101), (18, 48, 71)
    outside = inside = None
    cut = []
    for _ in range(8):
        data = adb("exec-out", "screencap", text=False, timeout=20)
        # adb can cut a capture short on a busy runner. Take another one.
        if len(data) < 16:
            cut.append(f"{len(data)} bytes")
            time.sleep(0.2)
            continue
        width, height, fmt, _space = struct.unpack_from("<4I", data)
        assert fmt in (1, 2), (width, height, fmt, len(data))
        size = 16 + width * height * 4
        if len(data) != size:
            cut.append(f"{len(data)} of {size} bytes")
            time.sleep(0.2)
            continue

        def pixel(x, y):
            col, row = point(panel, x, y)
            assert 0 <= col < width and 0 <= row < height
            start = 16 + 4 * (row * width + col)
            return tuple(data[start:start + 3])

        # Both sides of the panel boundary intersect the same gold stripe.
        outside, inside = pixel(-0.08, 0.3125), pixel(0.1, 0.3125)
        if (max(abs(a - b) for a, b in zip(outside, gold)) <= 5 and
                max(abs(a - b) for a, b in zip(inside, gold if front else blue)) <= 5):
            prism = [pixel(x / 20, y / 20) for x in range(8, 13) for y in range(3, 10)]
            if prism != previous:
                return prism
        time.sleep(0.2)
    if len(cut) == 8:
        raise AssertionError(f"Every screen capture was cut short: {cut}")
    raise AssertionError(f"Expected stripe in front={front} and updated prism, outside={outside}, "
                         f"inside={inside}, cut captures={cut}")


def fields(a, b, focus=None):
    visible = []
    for nodes in snapshots():
        ui = {n.get("text"): n for n in nodes if n.get("text")}
        ui.update({n.get("resource-id"): n for n in nodes if n.get("resource-id")})
        visible = [(n.get("resource-id"), n.get("text"), n.get("focused")) for n in nodes]
        if focus and (focus not in ui or ui[focus].get("focused") != "true"):
            continue
        if not focus and ("Show A" if a is None else "Hide A") not in ui:
            continue
        drafts = [re.sub(r"\D", "", ui[key].get("text", "")) if key in ui else None
                  for key in ("field-a", "field-b")]
        if drafts == [a, b]:
            return ui
    raise RuntimeError(f"Expected A={a!r}, B={b!r}, focus={focus}. Visible: {visible}")


def check_fields():
    shell("am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--ez", "fields", "true")
    ui = fields("", "")
    assert point(ui["field-a"])[1] < point(ui["field-b"])[1]
    x, y = point(ui["divider"])
    shell("input", "swipe", x, y, x + 180, y, 450)
    ui = fields("", "")
    assert point(ui["divider"])[0] > x

    shell("input", "tap", *point(ui["field-b"]))
    fields("", "", "field-b")
    shell("input", "text", "3")
    ui = fields("", "3", "field-b")
    shell("input", "tap", *point(ui["field-a"]))
    fields("", "3", "field-a")
    shell("input", "text", "1")
    ui = fields("1", "3", "field-a")
    shell("input", "tap", *point(ui["Swap"]))
    ui = fields("1", "3", "field-a")
    assert point(ui["field-a"])[1] > point(ui["field-b"])[1]
    shell("input", "text", "5")  # No tap after the swap.
    fields("15", "3", "field-a")
    if keyboard_shown():
        shell("input", "keyevent", "KEYCODE_BACK")

    shell("input", "tap", *point(fields("15", "3")["Hide A"]))
    shell("input", "tap", *point(fields(None, "3")["Show A"]))
    shell("input", "tap", *point(fields("", "3")["field-a"]))
    fields("", "3", "field-a")
    shell("input", "text", "6")
    ui = fields("6", "3", "field-a")
    shell("input", "tap", *point(ui["Reset"]))
    ui = fields("", "")
    assert point(ui["field-a"])[1] < point(ui["field-b"])[1]
    print("Verified divider movement, editor focus across reorder, removal and scope reset")


if __name__ == "__main__":
    shell("am", "start", "-W", "-S", "-n", PACKAGE + "/.MainActivity", "--ez", "canvas", "true")
    _, panel, _, created, _ = wait_for(FRONT, 0)
    check_pixels(panel, True)
    shell("input", "tap", *point(panel, 0.5, 0.3125))
    _, _, field, _, _ = wait_for(FRONT, 1)
    shell("input", "tap", *point(field))
    wait_for(answer="")
    shell("input", "text", "7")
    wait_for(answer="7")
    if keyboard_shown():
        shell("input", "keyevent", "KEYCODE_BACK")

    buttons, *_ = wait_for(FRONT, 1, "7")
    shell("input", "tap", *point(buttons[FRONT]))
    _, panel, _, count, angle = wait_for(BACK, 1, "7")
    assert count == created, (created, count)
    before = check_pixels(panel, False)
    shell("input", "swipe", *point(panel, 0.2, 0.45), *point(panel, 0.65, 0.45), 450)
    buttons, panel, _, _, after = wait_for(BACK, 1, "7")
    assert angle != after, (angle, after)
    check_pixels(panel, False, previous=before)
    shell("input", "tap", *point(buttons[BACK]))
    buttons, panel, _, count, _ = wait_for(FRONT, 1, "7")
    assert count == created, (created, count)
    check_pixels(panel, True)
    print("Verified both stripe orders, one tap through the stripe, drag, editor and surface lifetime")

    shell("input", "tap", *point(buttons["Reset"]))
    wait_for(FRONT, 0)
    print("Reset cleared the previous scope's input and taps")
    check_fields()
