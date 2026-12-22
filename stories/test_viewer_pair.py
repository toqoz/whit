"""Run the viewer against two deterministic, device-free bridge inputs for CI."""
import json
import os
from pathlib import Path
from select import select
import struct
import sys
import tempfile

import stories


# Overlapping lists. The browser test expects one story on each side alone.
STORIES = {
    'ios': ['position-pad', 'button', 'toggle'],
    'android': ['position-pad', 'button', 'slider'],
}


def fixture(fifo):
    # Only a small colored target, no copies of the real components. Use the
    # normal packet decoder and a real bridge for each side. The two sources
    # deliberately use the same frame numbers, input IDs and pixel colors.
    def paint(serial, x, y, color):
        start = (round(y * 576) - 10) * 960 + round(x * 960) - 10
        runs = [(start, 0)]
        for _ in range(19):
            runs.extend(((20, color), (940, 0)))
        runs.extend(((20, color), (960 * 576 - start - 19 * 960 - 20, 0)))
        data = b'RLE1' + b''.join(struct.pack('<II', n, c) for n, c in runs)
        header = struct.pack('<IIIIddd', 960, 576, len(data), serial, 0, 0, 0)
        sys.stdout.buffer.write(header + data)
        sys.stdout.buffer.flush()

    fd = os.open(fifo, os.O_RDWR)
    story, taps = 'position-pad', 0
    def mount():
        # A component other than the pad shows only how often it was tapped.
        paint(0, .5, .5 if story == 'position-pad' else .3, 0xffff9f65)

    def view(command):
        nonlocal story, taps
        if command != b'+':
            assert command[:1] == b'@'
            if command[1:].decode() == story:
                return
            story = command[1:].decode()
        taps = 0
        mount()

    mount()
    pending = b''
    while True:
        ready, _, _ = select([0, fd], [], [])
        if fd in ready:
            for command in os.read(fd, 4096).replace(b'+', b'+\n').split():
                view(command)
        if 0 in ready:
            data = os.read(0, 4096)
            if not data:
                return
            *lines, pending = (pending + data).split(b'\n')
            for line in lines:
                phase, x, y, serial = line.split()
                if story == 'position-pad':
                    paint(int(serial), float(x), float(y), 0xff5c92ff if phase == b'2' else 0xffaff045)
                elif phase == b'2':
                    taps += 1
                    paint(int(serial), .5 + .1 * taps, .3, 0xff5c92ff)


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == 'fixture':
        fixture(sys.argv[2])
    else:
        with tempfile.TemporaryDirectory() as tmp:
            commands = {}
            for name in stories.PLATFORMS:
                pipe = Path(tmp) / name
                os.mkfifo(pipe, 0o600)
                listing = json.dumps([dict(id=story, title=story.replace('-', ' ').capitalize(),
                                           framework='Test') for story in STORIES[name]])
                commands[name] = [
                    'bash', '-c', 'echo "Stories $0"; exec "$@"', listing,
                    'env', 'WHIT_RESET_FIFO=' + str(pipe),
                    stories.HERE / 'bridge/target/release/whit-stories-bridge',
                    sys.executable, Path(__file__).resolve(), 'fixture', pipe,
                ]
            sys.exit(stories.main(commands))
