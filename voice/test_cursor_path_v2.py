import math
import random
import unittest

import cursor_path_v2 as cp


class PathsV2(unittest.TestCase):
    def test_ends_exactly_and_within_caps(self):
        rng = random.Random(1)
        for style in ("arc", "loop", "infinity"):
            for end in [(900.0, 500.0), (130.0, 80.0), (101.0, 102.0), (1500.0, 900.0)]:
                p = cp.plan((100.0, 100.0), end, style, rng)
                self.assertLess(math.dist(p.at(p.duration), end), 1e-6)
                self.assertLess(math.dist(p.at(p.duration + 1), end), 1e-6)
                self.assertLessEqual(p.duration, 1.2 if p.style != "arc" else 0.6, style)

    def test_continuous_and_soft_at_both_ends(self):
        rng = random.Random(2)
        for style in ("arc", "loop", "infinity"):
            p = cp.plan((50.0, 600.0), (750.0, 200.0), style, rng)
            self.assertLess(math.dist(p.at(0), (50.0, 600.0)), 1e-6)
            n = 600
            pts = [p.at(p.duration * i / n) for i in range(n + 1)]
            steps = [math.dist(a, b) for a, b in zip(pts, pts[1:])]
            self.assertLess(max(steps), 25, style)
            self.assertLess(steps[0], max(steps) * 0.02, f"{style} starts with a jerk")
            self.assertLess(steps[-1], max(steps) * 0.02, f"{style} lands with a jerk")

    def test_short_hops_stay_plain(self):
        p = cp.plan((0.0, 0.0), (60.0, 0.0), "infinity", random.Random(4))
        self.assertEqual(p.style, "arc")

    def test_flourishes_are_rare_and_never_adjacent(self):
        rng = random.Random(5)
        styles = [cp.choose_style(rng, i) for i in range(400)]
        share = sum(s != "arc" for s in styles) / len(styles)
        self.assertLess(share, 0.3)
        for a, b in zip(styles, styles[1:]):
            self.assertFalse(a != "arc" and b != "arc")



class ModelClock(unittest.TestCase):
    def test_flight_after_idle_gap_is_animated(self):
        import cursor_paint_v2 as cpv
        m = cpv.CursorModelV2(start=(0.0, 0.0), seed=1)
        m.tick(1.0)                      # last tick, then the timer stops
        m.fly((600.0, 0.0), 30.0)        # 29 s later a new action
        m.tick(30.016)
        self.assertLess(m.pos[0], 100, "first frame after idle must not jump to the target")
        t, xs = 30.016, []
        while m.path is not None and t < 33:
            t += 0.016; m.tick(t); xs.append(m.pos[0])
        self.assertGreater(len(xs), 15)
        self.assertAlmostEqual(m.pos[0], 600.0, places=3)

if __name__ == "__main__":
    unittest.main()
