"""Host checks for the Release simulator's post-exit observations."""
from contextlib import redirect_stdout
from io import StringIO
import os
from pathlib import Path
from runpy import run_path
import struct
from subprocess import CompletedProcess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch


probe = run_path(str(Path(__file__).with_name("check-logbox.py")))
image = "macho 0123456789abcdef0123456789abcdef aarch64"


class Metrics(unittest.TestCase):
    def test_pid_only_console_requires_a_matching_terminal_diagnostic(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "trial-17.stderr"
            diagnostic = "Catalog fatal probe pid=17\nWHIT_NS pid=17 test lines=[]\nFatal error: 'try!'"
            terminal = probe["terminal"]
            with self.assertRaises(RuntimeError):
                terminal(path.parent, "trial", "dev.whit.catalog: 17")
            path.write_text(diagnostic)
            self.assertEqual(terminal(path.parent, "trial", "dev.whit.catalog: 17"), 17)
            self.assertFalse(path.exists())
            for data in ("", "Catalog fatal probe pid=17", diagnostic.replace("17", "18")):
                path.write_text(data)
                with self.assertRaises(RuntimeError):
                    terminal(path.parent, "trial", "dev.whit.catalog: 17")
            path.write_text(diagnostic)
            with self.assertRaises(RuntimeError):
                terminal(path.parent, "trial", "dev.whit.catalog: 19")

    def test_zero_deliveries_need_a_valid_meter_for_this_launch(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "trial-17"
            read = probe["read_meter"]
            path.write_bytes(struct.pack("<134I", 17, *([0]*133)))
            self.assertEqual(read(path.parent, "trial", 17), (0, 0))
            self.assertFalse(path.exists())
            for owner in (0, 18):
                path.write_bytes(struct.pack("<134I", owner, *([0]*133)))
                with self.assertRaises(RuntimeError):
                    read(path.parent, "trial", 17)

    def test_pid_and_image_filtering_partial_delivery_and_site_recovery(self):
        source = Path(__file__).resolve().parents[2] / "src/diagnostics.rs"
        site, = (i for i, line in enumerate(source.read_text().splitlines(), 1)
                 if 'panic!("Catalog release probe")' in line)
        location = f"rust.panic file=diagnostics.rs line={site} column=13"
        marker = f"rust.backtrace 1: [whit:v2 component {image} 0x123]"
        meters = {10: (0, 0), 11: (1, 2), 12: (1, 3), 13: (1, 5)}
        logs = {11: location, 12: marker.replace("0123", "1234"), 13: f"{location}\n{marker}",
                14: marker}
        decoder = CompletedProcess([], 0, stdout=f"{marker} => diagnostics.rs:{site}")
        output = StringIO()
        with patch.dict(os.environ, GITHUB_STEP_SUMMARY=""), redirect_stdout(output), \
                patch.dict(probe["panic"], symbolize=lambda *args: decoder):
            self.assertEqual(probe["measure"](meters, logs, None, image), 1)
        summary = output.getvalue()
        self.assertIn("| Sink returned | 3 | 3 | 10 |", summary)
        self.assertIn("| OSLog after exit | 2 | 1 | 1 |", summary)
        self.assertIn("Both checks passed in 1/4 exits", summary)
        self.assertIn("Decoded the panic site from frames in 1/4 exits", summary)
        self.assertIn("neither location nor component frames in 2/4 exits", summary)

    def test_fatal_regression_threshold(self):
        probe["check_delivery"](12, 20)
        with self.assertRaisesRegex(RuntimeError, "11/20"):
            probe["check_delivery"](11, 20)

    def test_payload_fails_even_with_no_sink_acknowledgement(self):
        with self.assertRaisesRegex(RuntimeError, "payload"):
            probe["measure"]({11: (0, 0)}, {11: "Catalog release probe"}, None, image)


if __name__ == "__main__":
    unittest.main()
