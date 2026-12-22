import unittest

from presentation import clock_bounds, check_gesture, distribution, window_matches


class PresentationTest(unittest.TestCase):
    def setUp(self):
        self.rows = [
            dict(id=1, phase=0, x=.25, y=.5, hid=100, sampled=105),
            dict(id=2, phase=1, x=.75, y=.5, hid=130, sampled=138),
            dict(id=3, phase=2, x=.75, y=.5, hid=160, sampled=167),
        ]

    def test_first_correct_pixel_within_each_interval(self):
        def frame(when, color, x, y=96):
            # Callback can run much later than the frame timestamp.
            return dict(display=when, received=when+90, color=color, x=x, y=y)

        frames = [
            frame(90, 'G', 80), frame(104, 'G', 80), frame(107, 'G', 80, 100),
            frame(111, 'G', 81), frame(113, 'G', 80), frame(117, 'G', 240),
            frame(140, 'G', 80), frame(142, 'R', 240), frame(160, 'G', 240),
            frame(168, 'G', 240), frame(175, 'R', 240),
        ]
        self.assertEqual(window_matches(self.rows, frames), [111, None, 175])
        self.assertEqual(window_matches(self.rows, []), [None, None, None])

    def test_phase_and_guest_position(self):
        g = [dict(phase=0,x=80,y=96), dict(phase=1,x=240,y=96), dict(phase=2,x=240,y=96)]
        trace = [['B',0,.25,.5], ['M',0,.75,.5], ['E',0,.75,.5]]
        check_gesture(self.rows, g, trace)
        for bad in (trace[:-1], trace[::-1], [trace[0], ['M',0,.5,.5], trace[2]]):
            with self.assertRaises(ValueError):
                check_gesture(self.rows, g, bad)

    def test_clock_bounds(self):
        rows = [dict(at=10,ingress=111,sent=120,received=23),
                dict(at=20,ingress=122,sent=130,received=31)]
        self.assertEqual(clock_bounds(rows), (99,101))
        rows[1]['sent'] = 150
        self.assertIsNone(clock_bounds(rows))

    def test_nearest_rank_and_missing(self):
        self.assertEqual(distribution([None]), {'count':0,'total':1})
        self.assertEqual(distribution([None, *range(1,21)]),
                         dict(count=20,total=21,p50=10.5,p95=19,max=20))


if __name__ == '__main__':
    unittest.main()
