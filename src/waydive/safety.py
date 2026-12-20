"""Safety policy: what needs a human "yes" before it happens.

Principles:

* Nothing is approved automatically. No timer turns a pending confirmation
  into a "yes"; a timeout or a missing dialog means **no**.
* Confirmation is asked in a separate dialog (``zenity``) while the controller
  is blocked inside the call, so the model cannot act - and cannot click the
  dialog - until the human answers.
* Rules are conservative: actions in terminals, password fields and anything
  that looks like a payment need confirmation. The list errs on asking.
"""

from __future__ import annotations

import re
import shutil
import subprocess
from dataclasses import dataclass, field
from typing import Callable, Protocol

TERMINAL_CLASSES = re.compile(
    r"konsole|yakuake|alacritty|kitty|foot|wezterm|xterm|ghostty|terminator|tilix|"
    r"gnome-terminal|ptyxis|cool-retro-term|terminal", re.I)

# Windows where any input needs a "yes": authentication prompts, secret
# stores, and launchers that run commands.
SENSITIVE_CLASSES = re.compile(
    r"polkit|kwallet|ksecret|pinentry|ksshaskpass|krunner|keepass|bitwarden|1password|"
    r"authentication", re.I)

PASSWORD_WORDS = re.compile(r"password|passphrase|heslo|hesla|\bpin\b|passcode|secret|tajn", re.I)

PAYMENT_WORDS = re.compile(
    r"pay(ment)?\b|checkout|zaplat|platb|plati|karta|card number|číslo karty|cvv|cvc|iban|"
    r"bank|purchase|buy now|koupit|objednat|order now|wallet|peněženk|transfer|převod", re.I)

DANGEROUS_TEXT = re.compile(r"\bsudo\b|\brm\s+-[a-z]*[rf]|\bmkfs|\bdd\s+if=|:\(\)\s*\{|\bchmod\s+777|curl[^|]*\|\s*(ba)?sh", re.I)

CARD_DIGITS = re.compile(r"(?:\d[ -]?){13,19}")


def _luhn_ok(digits: str) -> bool:
    nums = [int(c) for c in digits if c.isdigit()]
    if not 13 <= len(nums) <= 19:
        return False
    total = 0
    for i, n in enumerate(reversed(nums)):
        if i % 2:
            n *= 2
            if n > 9:
                n -= 9
        total += n
    return total % 10 == 0


def looks_like_card_number(text: str) -> bool:
    return any(_luhn_ok(m.group()) for m in CARD_DIGITS.finditer(text))


@dataclass
class ActionContext:
    kind: str                      # click | type | key | scroll | launch
    description: str               # human readable, shown in the dialog
    window_title: str = ""
    window_class: str = ""
    target_role: str = ""
    target_name: str = ""
    text: str = ""                 # typed text (never logged)
    key: str = ""


@dataclass
class Verdict:
    needs_confirmation: bool
    reasons: list[str] = field(default_factory=list)


def assess(ctx: ActionContext) -> Verdict:
    reasons: list[str] = []
    window = f"{ctx.window_class} {ctx.window_title}"
    if TERMINAL_CLASSES.search(ctx.window_class) or ctx.target_role == "terminal":
        reasons.append("action in a terminal")
    if SENSITIVE_CLASSES.search(window):
        reasons.append("authentication, secrets or command launcher window")
    if ctx.target_role == "password text" or PASSWORD_WORDS.search(ctx.target_name):
        reasons.append("password field")
    if PAYMENT_WORDS.search(window) or PAYMENT_WORDS.search(ctx.target_name):
        reasons.append("looks like payment or banking")
    if ctx.text:
        if looks_like_card_number(ctx.text):
            reasons.append("text looks like a card number")
        if DANGEROUS_TEXT.search(ctx.text):
            reasons.append("text contains a dangerous command")
    if ctx.key and re.search(r"ctrl\+alt\+(del|delete|backspace)|alt\+sysrq", ctx.key, re.I):
        reasons.append("system key combination")
    if ctx.kind == "launch" and TERMINAL_CLASSES.search(ctx.description):
        reasons.append("launching a terminal")
    return Verdict(bool(reasons), reasons)


class Confirmer(Protocol):
    def confirm(self, ctx: ActionContext, verdict: Verdict) -> bool: ...


class DenyAll:
    """Used when no interactive dialog is available: every risky action is refused."""

    def confirm(self, ctx: ActionContext, verdict: Verdict) -> bool:
        return False


class ZenityConfirmer:
    """Blocking yes/no dialog. Default button is "No"; timeout means "No"."""

    def __init__(self, timeout_s: int = 60,
                 runner: Callable[[list[str]], int] | None = None):
        self.timeout_s = timeout_s
        self._runner = runner or self._run

    @staticmethod
    def _run(cmd: list[str]) -> int:
        return subprocess.run(cmd, capture_output=True, timeout=None).returncode

    def confirm(self, ctx: ActionContext, verdict: Verdict) -> bool:
        text = (f"waydive wants to:\n\n{ctx.description}\n\n"
                f"Window: {ctx.window_title or '?'}\nWhy you are asked: {', '.join(verdict.reasons)}")
        cmd = ["zenity", "--question", "--title=Confirm action", f"--text={text}",
               "--ok-label=Allow once", "--cancel-label=Deny", "--default-cancel",
               f"--timeout={self.timeout_s}", "--no-markup", "--width=420"]
        return self._runner(cmd) == 0


def default_confirmer() -> Confirmer:
    return ZenityConfirmer() if shutil.which("zenity") else DenyAll()
