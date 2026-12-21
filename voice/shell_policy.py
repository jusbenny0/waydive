"""Which terminal commands the voice agent may run without asking.

Allowed without asking: read-only commands from a short list, as one simple
command (no pipes, redirections, `;`, `&&`, substitutions). Everything else
needs the human to say yes in a dialog (default No). Some commands are
refused outright (sudo, disk formatting, …): those the user runs himself.
Pure logic, unit tested.
"""
from __future__ import annotations

import re
import shlex
from dataclasses import dataclass

# read-only, safe with any arguments (unless a flag below makes them write)
# (no `env`, `nice`, `timeout` …: they run another program; no ping/dig/host:
# they send something out of the computer)
READ_ONLY = {
    "ls", "cat", "head", "tail", "wc", "file", "stat", "du", "df", "free", "uptime", "date", "cal",
    "whoami", "id", "pwd", "hostname", "uname", "lsblk", "lscpu", "lsusb", "lspci", "ps", "pgrep",
    "which", "whereis", "echo", "printf", "grep", "rg", "find", "fd", "tree", "realpath",
    "readlink", "basename", "dirname", "sort", "uniq", "cut", "diff", "cmp", "md5sum", "sha256sum",
    "printenv", "locale", "sensors", "nproc", "journalctl", "pactl", "wpctl", "kdotool",
    "fc-list", "lsof", "ip", "ss", "nmcli",
}
# commands with subcommands: only these subcommands are read-only
SUBCOMMANDS = {
    "git": {"status", "log", "diff", "show", "branch", "remote", "rev-parse", "blame", "shortlog", "describe", "tag"},
    "xdg-mime": {"query"},
    "systemctl": {"status", "is-active", "is-enabled", "list-units", "list-timers", "show", "--user"},
    "pacman": {"-Q", "-Qi", "-Ql", "-Qs", "-Si", "-Ss", "-Qe", "-Qm", "-Qdt"},
    "flatpak": {"list", "info", "search"},
    "nmcli": {"general", "device", "connection", "radio", "-t", "-f"},
    "ip": {"a", "addr", "address", "r", "route", "link", "-br", "-4", "-6", "-c"},
}
# git subcommands that only list when given no other arguments than these
GIT_LISTING = {"branch": {"-a", "-r", "-v", "-vv", "--all", "--list", "-l", "--show-current", "--remotes"},
               "tag": {"-l", "--list", "-n"}, "remote": {"-v", "show", "get-url"}}
# flags that make an otherwise read-only command change things or run others
WRITING_FLAGS = {
    "find": {"-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"},
    "fd": {"-x", "-X", "--exec", "--exec-batch"},
    "rg": {"--pre", "--pre-glob"},
    "tree": {"-o"},
    "file": {"-C", "--compile"},
    "sort": {"-o", "--output"},
    "journalctl": {"--vacuum-size", "--vacuum-time", "--vacuum-files", "--rotate", "--flush"},
    "nmcli": {"up", "down", "delete", "modify", "add", "connect", "disconnect", "off", "on"},
    "ip": {"add", "del", "delete", "set", "flush", "change", "replace"},
    "pactl": {"set-sink-volume", "set-sink-mute", "unload-module", "load-module", "set-default-sink"},
    "wpctl": {"set-volume", "set-mute", "set-default"},
    "kdotool": {"windowclose", "windowkill", "windowminimize", "windowactivate", "windowmove", "windowsize"},
}
# never, not even with a yes in the dialog
REFUSED = {"sudo", "su", "doas", "pkexec", "mkfs", "fdisk", "parted", "dd", "shred", "wipefs",
           "cryptsetup", "passwd", "chpasswd", "visudo", "crontab", "ssh", "scp", "sftp", "nc", "ncat",
           "curl", "wget", "systemd-run", "at", "eval", "exec"}
# changes that the dialog marks as dangerous
DESTRUCTIVE = {"rm", "rmdir", "mv", "chmod", "chown", "chgrp", "kill", "pkill", "killall", "truncate",
               "ln", "cp", "rsync", "git", "pacman", "yay", "paru", "flatpak", "pip", "npm", "systemctl",
               "reboot", "poweroff", "shutdown", "loginctl", "trash-put", "gio", "kwriteconfig6"}
SHELL_CHARS = re.compile(r"[|;&<>`$(){}\n\\*?~]")


@dataclass
class Decision:
    action: str          # "run", "ask", "refuse"
    reason: str
    argv: list[str] | None = None
    destructive: bool = False


def decide(command: str) -> Decision:
    command = command.strip()
    if not command:
        return Decision("refuse", "empty command")
    if len(command) > 2000:
        return Decision("refuse", "command too long")
    try:
        argv = shlex.split(command)
    except ValueError as e:
        return Decision("refuse", f"cannot parse: {e}")
    words = [w for w in re.split(r"[\s|;&()`$<>'\"]+", command) if w]  # also inside quotes
    names = {w.rsplit("/", 1)[-1] for w in words}
    names |= {n.split(".", 1)[0] for n in names if "." in n}  # mkfs.ext4
    hit = sorted(names & REFUSED)
    if hit:
        return Decision("refuse", f"{hit[0]} is not allowed from the voice window; run it yourself")
    destructive = bool(names & DESTRUCTIVE) or bool(re.search(r"(^|[^<])>(?!&)", command))
    # quoted text is literal: without shell features we run argv directly, no shell
    if SHELL_CHARS.search(re.sub(r"'[^']*'|\"[^\"]*\"", "", command)):
        return Decision("ask", "uses shell features (pipe, redirection, variables, wildcards)", None, destructive)
    prog = argv[0].rsplit("/", 1)[-1]
    if "/" in argv[0]:
        return Decision("ask", "runs a program by path", argv, destructive)
    if prog in SUBCOMMANDS:
        sub = next((a for a in argv[1:] if not a.startswith("--") or a in SUBCOMMANDS[prog]), None)
        if prog == "systemctl":
            sub = next((a for a in argv[1:] if not a.startswith("-")), None)
        if sub is None and prog != "pacman":
            sub = argv[1] if len(argv) > 1 else ""
        if prog == "pacman":
            sub = argv[1] if len(argv) > 1 else ""
        if sub not in SUBCOMMANDS[prog] and not (prog in READ_ONLY and sub == ""):
            return Decision("ask", f"{prog} {sub} may change the system", argv, destructive or prog in DESTRUCTIVE)
    elif prog not in READ_ONLY:
        return Decision("ask", f"{prog} is not on the read-only list", argv, destructive)
    if prog == "git" and len(argv) > 1 and argv[1] in GIT_LISTING:
        extra = [a for a in argv[2:] if a not in GIT_LISTING[argv[1]]]
        if argv[1] == "remote" and len(argv) > 2 and argv[2] in ("show", "get-url"):
            extra = []
        if extra:
            return Decision("ask", f"git {argv[1]} {extra[0]} may change the repository", argv, True)
    flags = {a.split("=", 1)[0] for a in argv[1:]}  # --output=file
    bad = WRITING_FLAGS.get(prog, set()) & flags
    if bad:
        return Decision("ask", f"{prog} {sorted(bad)[0]} changes things or runs another program", argv, True)
    if prog == "uniq" and len([a for a in argv[1:] if not a.startswith("-")]) > 1:
        return Decision("ask", "uniq with two files writes the second one", argv, True)
    return Decision("run", "read-only command", argv, False)
