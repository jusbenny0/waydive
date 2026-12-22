import array
import math
import unittest

import voice_core as vc


def tone(db: float, ms: int = 100) -> bytes:
    n = vc.RATE * ms // 1000
    amp = 32768 * 10 ** (db / 20) * math.sqrt(2)
    a = array.array("h", (int(max(-32768, min(32767, amp * math.sin(i / 5)))) for i in range(n)))
    return a.tobytes()


class Levels(unittest.TestCase):
    def test_rms_db(self):
        self.assertEqual(vc.rms_db(b""), -100.0)
        self.assertEqual(vc.rms_db(bytes(3200)), -100.0)
        self.assertAlmostEqual(vc.rms_db(tone(-20)), -20, delta=0.5)


class Endpoints(unittest.TestCase):
    def run_levels(self, levels, **kw):
        e = vc.Endpointer(**kw)
        return [e.feed(x) for x in levels], e

    def test_speech_then_silence_ends(self):
        lv = [-60] * 5 + [-25] * 10 + [-60] * 12
        states, e = self.run_levels(lv)
        self.assertEqual(states[:3], ["calibrating"] * 3)
        self.assertIn("speaking", states)
        self.assertEqual(states[-1], "done")
        self.assertEqual(states.index("done"), len(lv) - 1)  # 1200 ms of silence

    def test_short_pause_keeps_going(self):
        lv = [-60] * 3 + [-25] * 5 + [-60] * 8 + [-25] * 5 + [-60] * 3
        states, _ = self.run_levels(lv)
        self.assertNotIn("done", states)

    def test_click_is_not_speech(self):
        lv = [-60] * 3 + [-20] + [-60] * 5
        states, e = self.run_levels(lv)
        self.assertFalse(e.started)

    def test_noisy_room_raises_threshold(self):
        _, e = self.run_levels([-35] * 3)
        self.assertAlmostEqual(e.threshold, -23)
        states, e = self.run_levels([-35] * 3 + [-30] * 10)  # 5 dB above floor: not speech
        self.assertFalse(e.started)

    def test_no_speech_and_max(self):
        states, _ = self.run_levels([-60] * 81, no_speech_s=8)
        self.assertEqual(states[-1], "no_speech")
        states, _ = self.run_levels([-60] * 3 + [-25] * 400, max_s=30)
        self.assertEqual(states[-1], "done")
        self.assertEqual(len([s for s in states if s != "done"]), 299)


class Claude(unittest.TestCase):
    def test_args_only_waydive(self):
        a = vc.claude_args("otevři stažené", "/tmp/m.json")
        self.assertEqual(a[:2], ["-p", "otevři stažené"])
        self.assertEqual(a[a.index("--tools") + 1], "")
        self.assertEqual(a[a.index("--allowedTools") + 1], "mcp__waydive,mcp__waydive-shell")
        self.assertIn("--strict-mcp-config", a)
        self.assertNotIn("--resume", a)
        self.assertEqual(vc.claude_args("x", "m", resume="abc")[-2:], ["--resume", "abc"])

    def test_child_env_drops_parent_session(self):
        env = {"PATH": "/bin", "HOME": "/h", "CLAUDECODE": "1", "CLAUDE_CODE_ENTRYPOINT": "x",
               "ANTHROPIC_BASE_URL": "http://proxy", "CLAUDE_AGENT_SDK_VERSION": "1", "LANG": "cs_CZ.UTF-8"}
        self.assertEqual(vc.child_env(env), {"PATH": "/bin", "HOME": "/h", "LANG": "cs_CZ.UTF-8"})

    def test_mcp_config(self):
        self.assertEqual(vc.mcp_config("/b/waydive")["mcpServers"]["waydive"], {"command": "/b/waydive", "args": ["mcp"], "env": {}})
        self.assertEqual(vc.mcp_config("w", True)["mcpServers"]["waydive"]["env"], {"WAYDIVE_DRY_RUN": "1"})
        c = vc.mcp_config("w", False, "/run/s", ["py", "shell_mcp.py"])["mcpServers"]
        self.assertEqual(c["waydive"]["env"], {"WAYDIVE_PRESENCE_SOCK": "/run/s"})
        self.assertEqual(c["waydive-shell"], {"command": "py", "args": ["shell_mcp.py"], "env": {"WAYDIVE_PRESENCE_SOCK": "/run/s"}})  # commands wait too


class Events(unittest.TestCase):
    def test_tool_use_and_result(self):
        o = {"type": "assistant", "message": {"content": [
            {"type": "text", "text": "Otevírám."},
            {"type": "tool_use", "name": "mcp__waydive__open_path", "input": {"path": "~/Stažené"}},
            {"type": "tool_use", "name": "mcp__waydive__click", "input": {"element": 12, "button": "right"}},
            {"type": "tool_use", "name": "mcp__waydive__type_text", "input": {"text": "ahoj", "submit": True}}]}}
        self.assertEqual([l.text for l in vc.describe_event(o)],
                         ["Otevírám.", "→ open_path ~/Stažené", "→ click [12] right", "→ type_text “ahoj” + Enter"])
        r = {"type": "user", "message": {"content": [{"type": "tool_result", "is_error": True, "content": [{"type": "text", "text": "NOT DONE: denied\nmore"}]}]}}
        self.assertEqual(vc.describe_event(r)[0].kind, "error")
        self.assertEqual(vc.describe_event(r)[0].text.strip(), "NOT DONE: denied | more")

    def test_result_and_auth(self):
        ok = {"type": "result", "subtype": "success", "is_error": False, "duration_ms": 4200, "result": "Hotovo"}
        self.assertEqual(vc.describe_event(ok)[0].text, "Done in 4.2 s")
        bad = {"type": "result", "subtype": "success", "is_error": True, "result": "Failed to authenticate: OAuth session expired"}
        self.assertEqual(vc.describe_event(bad)[0].kind, "error")
        self.assertTrue(vc.auth_problem(bad))
        self.assertFalse(vc.auth_problem(ok))

    def test_mcp_not_connected(self):
        o = {"type": "system", "subtype": "init", "mcp_servers": [{"name": "waydive", "status": "failed"}]}
        self.assertEqual(vc.describe_event(o)[0].kind, "error")


class Shell(unittest.TestCase):
    def test_shell_tool_line(self):
        self.assertEqual(vc.describe_tool("mcp__waydive-shell__run_command", {"command": "df -h /home"}), "$ df -h /home")


if __name__ == "__main__":
    unittest.main()
