"""Tests that need no desktop: geometry, parsing, safety, keys, pointer loop."""

import io

import pytest

from waydive.atspi import Node, Snapshot
from waydive.audit import AuditLog, redact
from waydive.controller import ActionDenied, Desktop
from waydive.deciders.base import parse_json_action
from waydive.deciders.local_vlm import LocalVLM, parse_ui_tars
from waydive.geometry import (Rect, WindowFrame, image_point_to_global, norm1000_to_pixels,
                            smart_resize)
from waydive.input import Pointer, combo_events, is_ascii_typable, parse_combo
from waydive.kwin import KWin, WindowInfo, parse_geometry, parse_mouse
from waydive.safety import ActionContext, ZenityConfirmer, assess, looks_like_card_number


# ------------------------------------------------------------------ geometry

def test_window_frame_titlebar_offset():
    # Observed: KWin frame 1154.4x663.2 at (446,286); AT-SPI client 1154x635.
    wf = WindowFrame(Rect(446, 286, 1154.4, 663.2), client_width=1154, client_height=635)
    ox, oy = wf.client_origin
    assert round(oy - 286, 1) == 28.2
    g = wf.local_to_global(Rect(149, 46, 96, 30))  # Dolphin tab 'Docs'
    assert g.center == (round(ox + 197), round(oy + 61))


def test_image_point_to_global_with_scale_and_resize():
    area = Rect(446, 286, 1154, 663)          # logical window
    # physical capture 1442x829 (x1.25) resized to 1154x663 -> same as logical
    assert image_point_to_global(0, 0, sent_size=(1154, 663), captured_logical=area) == (446, 286)
    # resized to half: a point at (100,50) is logical (200,100) inside the window
    assert image_point_to_global(100, 50, sent_size=(577, 331), captured_logical=area) == (646, 386)


def test_norm1000():
    assert norm1000_to_pixels(500, 1000, 1280, 720) == (640, 720)


def test_smart_resize_multiple_of_28_and_budget():
    w, h = smart_resize(2560, 1545)
    assert w % 28 == 0 and h % 28 == 0
    assert w * h <= 1280 * 28 * 28
    assert abs(w / h - 2560 / 1545) < 0.05


# ------------------------------------------------------------------ kdotool parsing

def test_parse_kdotool_outputs():
    geo = "Window {0e80}\n  Position: 446,286\n  Geometry: 1154.4x663.2\n"
    assert parse_geometry(geo) == Rect(446, 286, 1154.4, 663.2)
    assert parse_mouse("x:1674 y:509 screen:0 window:{3910}") == (1674, 509)
    with pytest.raises(ValueError):
        parse_geometry("garbage")


# ------------------------------------------------------------------ keys

def test_combo_events_press_release_order():
    assert combo_events("ctrl+shift+t") == ["29:1", "42:1", "20:1", "20:0", "42:0", "29:0"]
    assert parse_combo("Enter") == [28]
    with pytest.raises(ValueError):
        parse_combo("ctrl+nosuchkey")


def test_ascii_detection():
    assert is_ascii_typable("hello world\n")
    assert not is_ascii_typable("žluťoučký")


# ------------------------------------------------------------------ pointer loop with fake KWin

class FakeScreen:
    """Simulates libinput acceleration: moves > 10 units are amplified 2x."""

    def __init__(self, x=100, y=100):
        self.x, self.y = x, y

    def runner(self, cmd):
        if cmd[:2] == ["ydotool", "mousemove"]:
            dx, dy = int(cmd[-2]), int(cmd[-1])
            k = 2.0 if max(abs(dx), abs(dy)) > 10 else 1.0
            self.x += round(dx * k)
            self.y += round(dy * k)

    def kwin_runner(self, cmd):
        return f"x:{self.x} y:{self.y} screen:0 window:{{x}}"


def test_pointer_closed_loop_converges():
    s = FakeScreen()
    p = Pointer(KWin(s.kwin_runner), s.runner, settle=0)
    for target in [(1500, 900), (3000, 200), (5, 5), (1702, 503)]:
        x, y = p.move(*target)
        assert abs(x - target[0]) <= 1 and abs(y - target[1]) <= 1


# ------------------------------------------------------------------ model output parsing

def test_parse_json_action_variants():
    a = parse_json_action('Sure!\n{"action":"click","element":12}')
    assert a.kind == "click" and a.element == 12
    a = parse_json_action('```json\n{"action":"type","element":"5","text":"ahoj","submit":true}\n```')
    assert a.kind == "type" and a.element == 5 and a.text == "ahoj" and a.submit
    a = parse_json_action('{"action":"click","point":[512, 88]}')
    assert a.point == (512.0, 88.0)
    assert parse_json_action("no idea").kind == "fail"


def test_parse_ui_tars():
    a = parse_ui_tars("Thought: open it\nAction: click(start_box='<|box_start|>(197,525)<|box_end|>')")
    assert a.kind == "click" and a.point == (197.0, 525.0)
    a = parse_ui_tars("Action: left_double(start_box='(10,20,30,40)')")
    assert a.kind == "double_click" and a.point == (20.0, 30.0)
    a = parse_ui_tars("Action: type(content='ahoj\\n')")
    assert a.kind == "type" and a.text == "ahoj" and a.submit
    a = parse_ui_tars("Action: hotkey(key='ctrl l')")
    assert a.kind == "key" and a.combo == "ctrl+l"
    assert parse_ui_tars("Action: finished(content='ok')").kind == "done"


def test_local_vlm_refuses_remote_endpoint():
    with pytest.raises(ValueError):
        LocalVLM("x", base_url="https://api.example.com/v1")
    LocalVLM("x", base_url="http://127.0.0.1:8080/v1")  # loopback is fine


def test_qwen_profile_maps_norm1000():
    d = LocalVLM("x", profile="qwen-vl")
    assert d.to_image_pixels((500, 500), (1280, 720)) == (640, 360)
    d = LocalVLM("x", profile="ui-tars")
    assert d.to_image_pixels((500, 500), (1280, 720)) == (500, 500)


# ------------------------------------------------------------------ safety

def test_safety_rules():
    assert assess(ActionContext("type", "t", window_class="org.kde.konsole", text="ls")).needs_confirmation
    assert assess(ActionContext("type", "t", target_role="password text", text="x")).needs_confirmation
    assert assess(ActionContext("click", "c", window_title="Checkout - Shop")).needs_confirmation
    assert assess(ActionContext("type", "t", text="4111 1111 1111 1111")).needs_confirmation
    assert assess(ActionContext("type", "t", text="sudo rm -rf /")).needs_confirmation
    assert not assess(ActionContext("click", "c", window_class="org.kde.dolphin",
                                    window_title="web — Dolphin", target_name="projekty")).needs_confirmation
    assert not assess(ActionContext("type", "t", window_class="org.kde.kate", text="Ahoj z KDE")).needs_confirmation


def test_card_number_luhn():
    assert looks_like_card_number("4111-1111-1111-1111")
    assert not looks_like_card_number("1234 5678 9012 3456")


def test_zenity_defaults_to_deny():
    seen = {}

    def runner(cmd):
        seen["cmd"] = cmd
        return 5  # zenity timeout exit code

    c = ZenityConfirmer(runner=runner)
    ctx = ActionContext("type", "type into Konsole", window_class="konsole", text="ls")
    assert c.confirm(ctx, assess(ctx)) is False
    assert "--default-cancel" in seen["cmd"]


# ------------------------------------------------------------------ controller guard + audit

class Recorder:
    def __init__(self, answer):
        self.answer, self.asked = answer, 0

    def confirm(self, ctx, verdict):
        self.asked += 1
        return self.answer


def _desk(tmp_path, answer, wm_class="org.kde.konsole"):
    win = WindowInfo("{w}", "Terminal", wm_class, 1, Rect(0, 0, 800, 600))
    d = Desktop(dry_run=True, confirmer=Recorder(answer), audit=AuditLog(tmp_path))
    d.kwin.active_window = lambda: win
    d.last_window = win
    d.last = Snapshot("Terminal", "konsole", [Node(1, "terminal", "", Rect(0, 0, 800, 600))])
    return d


def test_denied_action_raises_and_is_logged(tmp_path):
    d = _desk(tmp_path, answer=False)
    with pytest.raises(ActionDenied):
        d.type_text("echo secret-password", 1)
    log = d.audit.path.read_text()
    assert "confirm_answer" in log and "secret-password" not in log


def test_allowed_dry_run_does_not_leak_text(tmp_path):
    d = _desk(tmp_path, answer=True)
    r = d.type_text("hunter2", 1)
    assert r.ok and "dry-run" in r.detail
    assert d.confirmer.asked == 1
    assert "hunter2" not in d.audit.path.read_text()


def test_safe_action_needs_no_confirmation(tmp_path):
    d = _desk(tmp_path, answer=False, wm_class="org.kde.dolphin")
    d.last = Snapshot("x", "dolphin", [Node(1, "push button", "Back", Rect(10, 10, 20, 20))])
    assert d.click(1).ok and d.confirmer.asked == 0


def test_redact():
    assert redact({"text": "abc", "n": 1}) == {"text_len": 3, "n": 1}


def test_snapshot_render_and_find():
    s = Snapshot("web — Dolphin", "dolphin", [
        Node(1, "push button", "Back", Rect(10, 10, 20, 20), frozenset({"disabled"}), ("Press",)),
        Node(2, "text", "Location", Rect(0, 40, 300, 20), editable=True, text="/home"),
    ])
    out = s.render()
    assert "[1] push button 'Back' {disabled} actions=Press @(20,20)" in out
    assert "value='/home'" in out
    assert s.find("back")[0].id == 1


# ------------------------------------------------------------------ added safety guarantees

import threading

from waydive.safety import ActionContext as _Ctx
from waydive.screenshot import CaptureMismatch, check_scale


def test_sensitive_windows_always_confirm():
    for cls in ["org.kde.polkit-kde-authentication-agent-1", "org.kde.krunner", "pinentry-qt"]:
        assert assess(_Ctx("type", "t", window_class=cls, text="abc")).needs_confirmation


def test_coordinate_click_is_hit_tested_against_tree(tmp_path):
    d = _desk(tmp_path, answer=False, wm_class="org.kde.dolphin")
    d.last = Snapshot("x", "dolphin", [
        Node(1, "panel", "Terminal", Rect(0, 300, 800, 300)),
        Node(2, "terminal", "", Rect(0, 320, 800, 280)),
    ], window_id="{w}")
    with pytest.raises(ActionDenied):
        d.click(x=100, y=400)          # lands in the embedded terminal
    assert d.confirmer.asked == 1


def test_focused_password_field_needs_confirmation(tmp_path):
    d = _desk(tmp_path, answer=False, wm_class="org.kde.dolphin")
    d.last = Snapshot("x", "app", [Node(1, "password text", "", Rect(0, 0, 100, 20),
                                        frozenset({"focused"}), editable=True)], window_id="{w}")
    with pytest.raises(ActionDenied):
        d.type_text("hunter2")          # no element id: focused node is used
    with pytest.raises(ActionDenied):
        d.key("enter")


def test_stale_observation_is_refused(tmp_path):
    d = _desk(tmp_path, answer=True, wm_class="org.kde.dolphin")
    d.last = Snapshot("x", "dolphin", [Node(1, "push button", "Back", Rect(0, 0, 10, 10))],
                      window_id="{other}")
    with pytest.raises(ValueError, match="observe again"):
        d.click(1)


def test_no_action_while_confirmation_pending(tmp_path):
    started, release = threading.Event(), threading.Event()

    class Blocking:
        def confirm(self, ctx, verdict):
            started.set()
            release.wait(5)
            return False

    d = _desk(tmp_path, answer=False)
    d.confirmer = Blocking()
    errors = []
    th = threading.Thread(target=lambda: errors.append(pytest.raises(ActionDenied, d.type_text, "ls", 1)))
    th.start()
    assert started.wait(5)
    with pytest.raises(ActionDenied, match="pending"):
        d.key("enter")                  # e.g. the model trying to press the dialog's button
    release.set()
    th.join(5)


def test_check_scale():
    assert round(check_scale((1443, 829), Rect(0, 0, 1154.4, 663.2)), 2) == 1.25
    with pytest.raises(CaptureMismatch):
        check_scale((1500, 829), Rect(0, 0, 1154.4, 663.2))   # e.g. shadow on the sides


def test_mcp_desktop_init_from_worker_thread(monkeypatch):
    """Tools run in worker threads; lazy init must not call signal.signal there."""
    import threading
    from waydive import mcp_server

    class FakeBus:
        entered = 0
        def __enter__(self):
            FakeBus.entered += 1
        def __exit__(self, *a):
            pass

    monkeypatch.setattr(mcp_server, "_bus", FakeBus())
    monkeypatch.setattr(mcp_server, "_desktop", None)
    monkeypatch.setattr(mcp_server, "Desktop", lambda **kw: object())
    monkeypatch.setattr(mcp_server.atexit, "register", lambda *a, **k: None)
    out, errs = [], []

    def worker():
        try:
            out.append(mcp_server.desktop())
        except Exception as e:  # pragma: no cover - the bug this guards
            errs.append(e)

    ts = [threading.Thread(target=worker) for _ in range(4)]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    assert not errs
    assert FakeBus.entered == 1 and len({id(o) for o in out}) == 1
