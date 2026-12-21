import unittest

from input_watch import EV_ABS, EV_KEY, EV_REL, Activity


class Act(unittest.TestCase):
    def test_key_press_counts_release_not(self):
        a = Activity()
        self.assertFalse(a.feed(1, EV_KEY, 30, 0, 0.0))
        self.assertFalse(a.feed(1, EV_KEY, 30, 2, 0.0))  # autorepeat
        self.assertTrue(a.feed(1, EV_KEY, 30, 1, 0.0))

    def test_small_jitter_is_ignored_real_move_counts(self):
        a = Activity()
        self.assertFalse(a.feed(2, EV_REL, 0, 3, 0.0))
        self.assertFalse(a.feed(2, EV_REL, 1, -2, 0.1))
        self.assertFalse(a.feed(2, EV_REL, 0, 4, 0.9))   # new window: starts again
        moved = [a.feed(2, EV_REL, 0, 8, 1.0 + i * 0.02) for i in range(5)]
        self.assertEqual(moved, [False, False, False, True, True])

    def test_wheel_is_not_movement(self):
        a = Activity()
        self.assertFalse(any(a.feed(2, EV_REL, 8, 5, i * 0.01) for i in range(20)))

    def test_touchpad_absolute(self):
        a = Activity()
        self.assertFalse(a.feed(3, EV_ABS, 0, 1000, 0.0))  # first sample only sets the origin
        self.assertFalse(a.feed(3, EV_ABS, 0, 1050, 0.05))
        self.assertTrue(a.feed(3, EV_ABS, 0, 1200, 0.1))

    def test_quiet_after_continue(self):
        a = Activity()
        a.quiet(10.0, 1.0)
        self.assertFalse(a.feed(1, EV_KEY, 272, 1, 10.5))
        self.assertTrue(a.feed(1, EV_KEY, 272, 1, 11.1))


if __name__ == "__main__":
    unittest.main()
