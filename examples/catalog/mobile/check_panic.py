"""Verify only the public location and binary markers from a running Catalog."""
import os
from pathlib import Path
import re
import subprocess
import time


def check_panic(read_log, symbols, image, *, release):
    # The hook, caller and panic live in the same file. Require the panic line.
    source = Path(__file__).resolve().parents[1] / "src/diagnostics.rs"
    message = "Catalog release probe" if release else "Catalog LogBox demo"
    site, = (n for n, line in enumerate(source.read_text().splitlines(), 1)
             if f'panic!("{message}")' in line)
    header = re.compile(rf"rust\.panic file=diagnostics\.rs line={site} column=[1-9]\d*")
    marker = re.compile(r"rust\.backtrace \d+: \[whit:v2 component "
                        + re.escape(image) + r" 0x[0-9a-f]+\]")
    # Release can have only line tables. Debug must also recover the function.
    name = "" if release else "demo_catalog_panic"
    origin = re.compile(rf" => .*{name}.*diagnostics\.rs:{site}\b")
    whit = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/whit"
    deadline = time.monotonic() + 75
    info = ""
    while time.monotonic() < deadline:
        time.sleep(2)
        log = read_log()
        if release and message in log:
            raise RuntimeError("Release logged the panic payload")
        frames = marker.findall(log)
        location = header.search(log)
        info = f"{len(frames)} matching frames, panic location found: {bool(location)}"
        if not frames or not location:
            continue
        # Do not feed the header, function names or source paths to the decoder.
        result = subprocess.run([whit, "symbolize", "--symbols", symbols], text=True,
                                input="\n".join(frames), capture_output=True, timeout=30)
        for line in result.stdout.splitlines():
            if origin.search(line):
                if result.returncode:
                    raise RuntimeError(f"Could not decode the full component stack: {result.stderr}")
                for summary in result.stderr.splitlines():
                    if summary.startswith("whit: component "):
                        print(summary)
                subprocess.run([whit, "symbolize", "--strict", "--symbols", symbols],
                               input=marker.search(line)[0], text=True, check=True, timeout=30)
                print(f"Recovered {location[0]} from {image}")
                return
        relevant = [line for line in result.stdout.splitlines() if "diagnostics.rs" in line]
        info += f"\n{result.stderr[:1000]}\n{relevant[:5]}"
    raise RuntimeError(f"No symbolicated panic site for {image}. {info}")
