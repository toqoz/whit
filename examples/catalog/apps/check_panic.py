"""Verify only the public location and binary markers from a running Catalog."""
import os
from pathlib import Path
import re
import subprocess
import time


def patterns(image, *, release):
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
    return message, header, marker, origin


def symbolize(symbols, frames, *, strict=False):
    whit = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/whit"
    args = [whit, "symbolize", "--symbols", symbols]
    if strict:
        args.append("--strict")
    # Do not feed the header, function names or source paths to the decoder.
    return subprocess.run(args, text=True, input="\n".join(frames), capture_output=True, timeout=30)


def check_panic(read_log, symbols, image, *, release):
    message, header, marker, origin = patterns(image, release=release)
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
        result = symbolize(symbols, frames)
        for line in result.stdout.splitlines():
            if origin.search(line):
                if result.returncode:
                    raise RuntimeError(f"Could not decode the full component stack: {result.stderr}")
                for summary in result.stderr.splitlines():
                    if summary.startswith("whit: component "):
                        print(summary)
                strict = symbolize(symbols, [marker.search(line)[0]], strict=True)
                if strict.returncode:
                    raise RuntimeError(strict.stderr)
                print(strict.stdout.strip())
                print(f"Recovered {location[0]} from {image}")
                return
        relevant = [line for line in result.stdout.splitlines() if "diagnostics.rs" in line]
        info += f"\n{result.stderr[:1000]}\n{relevant[:5]}"
    raise RuntimeError(f"No symbolicated panic site for {image}. {info}")
