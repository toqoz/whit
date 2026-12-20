"""Run locally with python3 test_verify.py. No Apple SDK needed."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class VerifyTest(unittest.TestCase):
    anchors = [(0.2, 0.4), (0.8, 0.4), (0.3, 0.6), (0.7, 0.6)]

    def setUp(self):
        points = self.anchors[:1]
        for (a, b), (u, v) in zip(self.anchors, self.anchors[1:]):
            points.extend((a+(u-a)*t/20, b+(v-b)*t/20) for t in range(1, 21))
        self.touches = [(kind, i/30, *point) for i, (kind, point) in
                        enumerate(zip('B' + 'M'*60 + 'E', points + points[-1:]))]
        self.frames = [('B', .5, .5)] + [('G', *p) for p in points] + [('R', .7, .6)]

    def verify(self, expected):
        with tempfile.TemporaryDirectory() as directory:
            for name, data in [('touches', self.touches), ('frames', self.frames)]:
                with open(Path(directory) / (name + '.csv'), 'w') as f:
                    csv.writer(f).writerows(data)
            run = subprocess.run([sys.executable, Path(__file__).with_name('verify.py'), directory],
                                 capture_output=True, text=True)
            self.assertEqual(run.returncode == 0, expected, run.stderr + run.stdout)

    def test_valid(self):
        self.verify(True)

    def test_allows_coalescing(self):
        self.frames = self.frames[:1] + self.frames[1:-1:2] + self.frames[-1:]
        self.verify(True)

    def test_no_intermediate_frames(self):
        self.frames = self.frames[:1] + self.frames[-1:]
        self.verify(False)

    def test_only_anchors(self):
        self.frames[1:-1] = [('G', *p) for p in self.anchors for _ in range(5)]
        self.verify(False)

    def test_vertical_flip(self):
        self.frames = [(c, x, 1-y) for c, x, y in self.frames]
        self.verify(False)

    def test_lift_midway(self):
        self.touches[14] = ('E', *self.touches[14][1:])
        self.verify(False)

    def test_tap(self):
        self.touches = self.touches[:1] + self.touches[-1:]
        self.verify(False)

    def test_missing_release(self):
        self.frames.pop()
        self.verify(False)


if __name__ == '__main__':
    unittest.main()
