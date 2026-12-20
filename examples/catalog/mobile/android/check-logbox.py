"""Exercise a caught Rust panic on a dedicated Debug Catalog emulator."""
from pathlib import Path
from runpy import run_path

# Reuse the accessibility and ADB helpers without running the restoration demo.
helpers = run_path(str(Path(__file__).with_name("check-restore.py")))
shell, tap, button, wait_for = (helpers[key] for key in ("shell", "tap", "button", "wait_for"))
shell("am", "start", "-W", "-S", "-n", "dev.whit.catalog/.MainActivity", "--ez", "logbox", "true")
tap(wait_for("panic banner", lambda n: "Catalog LogBox demo" in n.get("text", "")))
wait_for("panic origin", lambda n: "diagnostics.rs:" in n.get("text", ""))
tap(wait_for("backtrace", lambda n: "Rust backtrace (" in n.get("text", "")))
wait_for("first Rust frame", lambda n: n.get("text", "").startswith("0:"))
tap(button("Clear all"))
button("Sync +10")
assert "dumped" in shell("uiautomator", "dump", "/sdcard/whit-catalog.xml")
assert "Catalog LogBox demo" not in shell("cat", "/sdcard/whit-catalog.xml")
print("Caught a Rust panic, inspected its stack, cleared LogBox and continued using Catalog")
