import math
import random
import unittest

import cursor_path as cp


class Paths(unittest.TestCase):
    def test_ends_exactly_on_target(self):
        rng = random.Random(1)
        for style in ("arc", "loop", "infinity"):
            for end in [(900.0, 500.0), (130.0, 80.0), (101.0, 102.0)]:
                p = cp.plan((100.0, 100.0), end, style, rng)
                self.assertEqual(p.at(p.duration), end)
                self.assertEqual(p.at(p.duration + 1), end)
                last = p.at(p.duration - 1e-9)
                self.assertLess(math.dist(last, end), 0.5, style)

    def test_starts_at_start_and_is_continuous(self):
        rng = random.Random(2)
        for style in ("arc", "loop", "infinity"):
            p = cp.plan((50.0, 600.0), (1200.0, 200.0), style, rng)
            self.assertLess(math.dist(p.at(0), (50.0, 600.0)), 1e-6)
            steps = 600
            prev = p.at(0)
            for i in range(1, steps + 1):
                q = p.at(p.duration * i / steps)
                self.assertLess(math.dist(prev, q), 40, f"{style} jumps at step {i}")
                prev = q

    def test_flourish_shapes_and_timing(self):
        rng = random.Random(3)
        arc = cp.plan((0.0, 0.0), (800.0, 0.0), "arc", rng)
        loop = cp.plan((0.0, 0.0), (800.0, 0.0), "loop", rng)
        inf = cp.plan((0.0, 0.0), (800.0, 0.0), "infinity", rng)
        self.assertEqual(len(arc.segments), 1)
        self.assertEqual([s.kind for s in loop.segments], ["bezier", "loop", "bezier"])
        self.assertEqual([s.kind for s in inf.segments], ["bezier", "infinity", "bezier"])
        self.assertLessEqual(arc.duration, 0.6)
        self.assertLessEqual(inf.duration, 1.4)  # the longest wait before a click
        # the loop really goes round: it reaches points away from the straight line
        ys = [abs(loop.at(loop.segments[0].duration + loop.segments[1].duration * k / 20)[1]) for k in range(21)]
        self.assertGreater(max(ys), 30)

    def test_short_hops_stay_plain(self):
        p = cp.plan((0.0, 0.0), (60.0, 0.0), "infinity", random.Random(4))
        self.assertEqual(len(p.segments), 1)

    def test_easing(self):
        self.assertEqual(cp.ease_in_out(0), 0)
        self.assertEqual(cp.ease_in_out(1), 1)
        self.assertAlmostEqual(cp.ease_in_out(0.5), 0.5)
        self.assertEqual(cp.ease_out(1), 1)

    def test_choose_style(self):
        rng = random.Random(5)
        styles = [cp.choose_style(rng, i) for i in range(9)]
        self.assertEqual(styles.count("arc"), 6)
        for a, b in zip(styles, styles[1:]):
            self.assertFalse(a != "arc" and b != "arc")


if __name__ == "__main__":
    unittest.main()
