"""Bar states (K8, 22. 12.): paused says so, speaking keeps the left icon, done/error have no Stop."""
import os
import unittest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PyQt6.QtWidgets import QApplication  # noqa: E402

app = QApplication.instance() or QApplication([])
import skin  # noqa: E402


class BarStates(unittest.TestCase):
    def bar(self, state, text=None):
        b = skin.TopBar()
        b.set_state(state, text)
        return b

    def test_paused_says_paused(self):
        d = self.bar("paused").spec()
        self.assertEqual(d["text"], "Paused")
        self.assertNotIn("working", d["text"])

    def test_speaking_keeps_left_icon_like_working(self):
        w, s = self.bar("working", "Opening KWrite").spec(), self.bar("speaking", "Opening KWrite").spec()
        self.assertTrue(s["left"])
        b = skin.TopBar()
        self.assertEqual(b.text_box(w, 880)[0], b.text_box(s, 880)[0], "text starts at the same x")

    def test_no_grey_stop_when_nothing_runs(self):
        for st in ("done", "error"):
            b = self.bar(st, "Finished")
            self.assertEqual(b.spec()["stop"], "hidden")
            b.grab()                                  # paints
            self.assertNotIn("stop", [n for _, n in b._buttons], st)
        b = self.bar("working", "x")
        b.grab()
        self.assertIn("stop", [n for _, n in b._buttons])


if __name__ == "__main__":
    unittest.main()
