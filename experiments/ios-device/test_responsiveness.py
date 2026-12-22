"""Run with python3 test_responsiveness.py."""
import unittest

from responsiveness import report


class ResponseTest(unittest.TestCase):
    def setUp(self):
        self.trace = dict(inputs=[], pixels=[])
        self.guest = []

    def point(self, mode, phase, x, draw=True):
        i = len(self.trace["inputs"]) + 1
        at = 10 * i
        self.trace["inputs"].append(dict(mode=mode, phase=phase, at=at, sourceAt=at-3, id=i, x=x, y=.5))
        t = 100000 + at
        self.guest.append(("BME"[phase], t+2, x, .5))
        if draw:
            self.trace["pixels"].append(dict(mode=mode, seq=i, id=i, x=x, y=.5, color=1,
                                              received=at+7, decoded=at+8, drawn=at+9, raf=at+10,
                                              ingress=t, hid=t+1, sampled=t+4, sent=t+5))

    def test_separate_clocks_and_optional_fifo(self):
        self.point("paced-320", 0, .18)
        self.point("paced-320", 1, .4)
        self.point("continuous", 0, .15)
        draws = {("M", t): (t + .5, t + 1, t + 1.5) for t in (100022, 100999)}
        result = report(self.trace, self.guest, draws)
        self.assertEqual(result["firstPress"]["sourceToCanvasMs"]["p50"], 12)
        self.assertEqual(result["otherPress"]["dispatchMs"]["p50"], 3)
        paced = result["paced"]
        self.assertEqual(paced["guestToSampleMs"]["p50"], 2)
        self.assertEqual(paced["displayToPublishMs"]["p50"], .5)
        self.assertEqual(paced["notifyToSampleMs"]["p50"], .5)
        self.assertEqual(paced["transportResidualMs"]["p50"], 2)
        draws["M", 100022] = (100022.5, 100023, 0)
        self.assertNotIn("notifyToSampleMs", report(self.trace, self.guest, draws)["paced"])
        self.guest[1] = ("M", 100022, .9, .5)
        self.assertNotIn("guestToSampleMs", report(self.trace, self.guest, draws)["paced"])

    def test_coalesced_burst_and_overwritten_frame(self):
        self.point("burst", 1, .2, False)
        self.point("burst", 1, .4)
        self.trace["pixels"][-1].update(x=.2, raf=40)
        self.point("burst", 1, .6)
        self.point("burst", 2, .6, False)
        burst = report(self.trace, self.guest, {})["burst"]
        self.assertEqual((burst["requested"], burst["inputs"], burst["matched"]), (60, 3, 2))
        self.assertEqual((burst["beforeLift"], burst["beforeLiftSource"], burst["lastAtRaf"]), (2, 1, 1))
        self.assertEqual(burst["sourceToCanvasMs"]["max"], 22)


if __name__ == "__main__":
    unittest.main()
