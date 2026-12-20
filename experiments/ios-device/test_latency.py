"""Run with python3 test_latency.py, without a Simulator."""
import unittest

from latency import check_order, continuous, paced, verify


class TimingTest(unittest.TestCase):
    def setUp(self):
        self.inputs, self.pixels, self.guest = [], [], []
        for width in (320, 480):
            for i in range(16):
                self.point(f"paced-{width}", i / 16)
        self.point("continuous", 0, 0)
        for i in range(1, 31):
            self.point("continuous", i / 30)
        self.point("continuous", 1, 2)

    def point(self, mode, t, phase=1):
        i = len(self.inputs) + 1
        at = 10 * i
        # Deliberately disjoint browser and host epochs.
        host = 1e6 + at
        x, y = .15 + .7 * t, .28 + .47 * t
        self.inputs.append(dict(mode=mode, phase=phase, id=i, at=at, x=x, y=y))
        self.guest.append(("BME"[phase], host + 2, x, y))
        self.pixels.append(dict(mode=mode, id=i, seq=i, color=2 if phase == 2 else 1,
                                x=x, y=y, received=at+7, decoded=at+8, drawn=at+9,
                                ingress=host, hid=host+1, sampled=host+3, encoded=host+4, sent=host+5))

    def summary(self):
        check_order(self.inputs, self.pixels)
        return dict(paced=paced(self.inputs, self.pixels, self.guest),
                    continuous=continuous(self.inputs, self.pixels))

    def test_separate_clocks(self):
        self.guest[0] = ("M", 0, .15, .28)
        result = self.summary()
        verify(result)
        p = result["paced"]
        self.assertEqual(p["invalidGuest"], 1)
        self.assertEqual(p["transportResidualMs"]["p50"], 2)
        self.assertEqual(p["transportAndDecodeMs"]["p50"], 3)
        self.assertEqual(p["canvasMs"]["n"], 32)

    def test_invalid_ids(self):
        for row, bad in [(self.inputs[1], None), (self.inputs[1], 1),
                         (self.pixels[1], None), (self.pixels[1], 3), (self.pixels[1], 0)]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                original = row.pop("id")
                if bad is not None:
                    row["id"] = bad
                try:
                    self.summary()
                finally:
                    row["id"] = original

    def test_clock_order(self):
        for key in ("received", "decoded", "hid", "sampled", "sent"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                original = self.pixels[1][key]
                self.pixels[1][key] = 0
                try:
                    verify(self.summary())
                finally:
                    self.pixels[1][key] = original

    def test_paced_requires_all_pixels_and_exact_watermark(self):
        self.pixels[1]["id"] = 1
        self.pixels[2]["x"] += .2
        result = self.summary()
        self.assertEqual(result["paced"]["matched"], 30)
        with self.assertRaises(ValueError):
            verify(result)

    def test_coalesced_drag_newer_watermark_duplicate_and_late_frame(self):
        # Keep only moves 6, 21 and 30, each captured after a newer HID send.
        for i in (39, 54, 63):
            f = self.pixels[i]
            f["color"] = 1
            f["x"], f["y"] = self.inputs[i-1]["x"], self.inputs[i-1]["y"]
        self.pixels[40].update(x=self.pixels[39]["x"], y=self.pixels[39]["y"])
        self.pixels = self.pixels[:32] + [self.pixels[i] for i in (39, 40, 54, 63)]
        result = self.summary()
        verify(result)
        drag = result["continuous"]
        self.assertEqual((drag["matched"], drag["beforeLift"], drag["afterLift"]), (3, 2, 1))
        self.assertEqual(drag["newerMovesAtDraw"]["max"], 1)
        self.assertEqual(drag["matchedPct"], 10)
        self.pixels.pop(-2)
        with self.assertRaises(ValueError):
            verify(self.summary())

    def test_sparse_burst_is_reported_against_all_requests(self):
        for phase, t in [(0, 0), (1, .25), (1, .75), (2, 1)]:
            self.point("burst", t, phase)
        for f in self.pixels[-3:]:
            f.update(raf=700, checked=f["drawn"]+.5)
        result = self.summary()
        result["burst"] = drag = continuous(self.inputs, self.pixels, "burst")
        verify(result)
        self.assertEqual((drag["requested"], drag["moves"], drag["matched"]), (60, 2, 2))
        self.assertEqual((drag["matchedPct"], drag["matchedOfDeliveredPct"]), (3.33, 100))
        self.assertEqual(drag["lastAtRaf"], 0)  # Overwritten by red release.
        self.assertEqual(drag["observerMs"]["p95"], .5)

    def test_empty_burst_is_nonfatal(self):
        self.point("burst", 0, 0)
        self.point("burst", 1, 2)
        result = self.summary()
        result["burst"] = continuous(self.inputs, self.pixels, "burst")
        verify(result)
        self.assertEqual(result["burst"]["canvasMs"], {"n": 0})


if __name__ == "__main__":
    unittest.main()
