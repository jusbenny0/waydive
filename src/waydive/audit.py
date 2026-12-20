"""Local audit log (JSON lines). Nothing leaves the machine.

Typed text is never written, only its length. Logs live in
``$XDG_STATE_HOME/waydive/`` (default ``~/.local/state``) with
``0700`` directory permissions.
"""

from __future__ import annotations

import json
import os
import time
from pathlib import Path
from typing import Any


def state_dir() -> Path:
    base = os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")
    d = Path(base) / "waydive"
    d.mkdir(parents=True, exist_ok=True)
    os.chmod(d, 0o700)
    return d


REDACT_KEYS = {"text", "value", "password"}


def redact(fields: dict[str, Any]) -> dict[str, Any]:
    out = {}
    for k, v in fields.items():
        if k in REDACT_KEYS and isinstance(v, str):
            out[f"{k}_len"] = len(v)
        else:
            out[k] = v
    return out


class AuditLog:
    def __init__(self, directory: Path | None = None):
        self.directory = directory or state_dir()

    @property
    def path(self) -> Path:
        return self.directory / f"audit-{time.strftime('%Y-%m-%d')}.jsonl"

    def write(self, event: str, **fields: Any) -> None:
        rec = {"ts": round(time.time(), 3), "event": event, **redact(fields)}
        with open(self.path, "a", encoding="utf-8") as f:
            f.write(json.dumps(rec, ensure_ascii=False, default=str) + "\n")
