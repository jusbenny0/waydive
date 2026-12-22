"""Which terminal commands the voice agent may run without asking.

Allowed without asking: read-only commands from a short list, as one simple
command (no pipes, redirections, `;`, `&&`, substitutions). Everything else
needs the human to say yes in a dialog (default No). Some commands are
refused outright (sudo, disk formatting, …): those the user runs himself.
Pure logic, unit tested.
"""
from __future__ import annotations

import os
import re
import shlex
from dataclasses import dataclass

# read-only, safe with any arguments (unless a flag below makes them write)
# (no `env`, `printenv`, `nice`, `timeout` …: they run another program or show
# tokens; no ping/dig/host: they send something out of the computer)
READ_ONLY = {
    "ls", "cat", "head", "tail", "wc", "file", "stat", "du", "df", "free", "uptime", "date", "cal",
    "whoami", "id", "pwd", "hostname", "uname", "lsblk", "lscpu", "lsusb", "lspci", "ps", "pgrep",
    "which", "whereis", "echo", "printf", "grep", "rg", "find", "fd", "tree", "realpath",
    "readlink", "basename", "dirname", "sort", "uniq", "cut", "diff", "cmp", "md5sum", "sha256sum",
    "locale", "sensors", "nproc", "journalctl", "fc-list", "lsof", "ss",
}
# commands with subcommands: only these subcommands are read-only (an allowlist, never a denylist)
SUBCOMMANDS = {
    "git": {"status", "log", "diff", "show", "branch", "rev-parse", "blame", "shortlog", "describe", "tag", "stash",
            "ls-files"},
    "xdg-mime": {"query"},
    "systemctl": {"status", "is-active", "is-enabled", "list-units", "list-timers", "show"},
    "pacman": {"-Q", "-Qi", "-Ql", "-Qs", "-Si", "-Ss", "-Qe", "-Qm", "-Qdt"},
    "flatpak": {"list", "info", "search"},
    "pactl": {"list", "info", "stat", "get-default-sink", "get-default-source", "get-sink-volume",
              "get-sink-mute", "get-source-volume", "get-source-mute"},
    "wpctl": {"status", "inspect", "get-volume"},
}
# nmcli and ip: object + verb pairs that only show (None = no verb given)
NMCLI_OK = {("general", None), ("general", "status"), ("device", None), ("device", "status"), ("device", "show"),
            ("connection", None), ("connection", "show"), ("radio", None), ("radio", "all"), ("radio", "wifi"),
            ("device", "wifi")}
IP_OBJECTS = {"a", "addr", "address", "r", "ro", "route", "l", "link", "n", "neigh"}
# git subcommands that only list when given no other arguments than these
GIT_LISTING = {"branch": {"-a", "-r", "-v", "-vv", "--all", "--list", "-l", "--show-current", "--remotes"},
               "tag": {"-l", "--list", "-n"}, "stash": {"list"}}
# flags that make an otherwise read-only command change things or run others:
# short letters (also found inside bundles like -uo) and long names (also
# abbreviated, GNU style: --out = --output; also --name=value)
WRITING_FLAGS = {
    "find": ({"-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"}, ""),
    "fd": ({"--exec", "--exec-batch"}, "xX"),
    "rg": ({"--pre", "--pre-glob", "--hidden", "--no-ignore", "--unrestricted"}, "u."),
    "grep": ({"--recursive", "--dereference-recursive", "--directories"}, "rRd"),
    "tree": ({"--output"}, "o"),
    "file": ({"--compile"}, "C"),
    "sort": ({"--output", "--compress-program"}, "o"),
    "ss": ({"--diag", "--kill"}, "DK"),
    "date": ({"--set"}, "s"),
    "nmcli": ({"--show-secrets"}, "s"),
    "pactl": ({"--server"}, "s"),
    "systemctl": ({"--host", "--machine"}, "HM"),
    "journalctl": ({"--cursor-file", "--vacuum-size", "--vacuum-time", "--vacuum-files", "--rotate", "--flush", "--sync",
                    "--setup-keys", "--update-catalog", "--relinquish-var", "--smart-relinquish-var"}, ""),
    "git": ({"--output", "--ext-diff", "--textconv", "--exec-path"}, ""),
}
# files whose contents never go to the model (keys, tokens, passwords, browser data)
SECRET = re.compile(
    r"(^|/)(\.ssh|\.gnupg|\.password-store|\.pki|\.aws|\.kube|\.docker|keyrings|kwalletd?|"
    r"BraveSoftware|google-chrome|chromium|\.mozilla|\.config/(Claude|gh|hub|rclone)|\.claude|"
    r"\.netrc|\.git-credentials|\.pgpass|\.npmrc|\.pypirc|\.env(\..*)?|shadow|gshadow|"
    r"environ|[^/]*(id_rsa|id_ed25519|id_ecdsa|token|secret|credential|password|_history|logins\.json)[^/]*|[^/]*\.(pem|key|p12|pfx|kdbx))(/|$)",
    re.IGNORECASE)
HOME = os.path.expanduser("~")
GIT_SAFE = ["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=",
            "-c", "core.pager=cat", "--no-pager"]
# never, not even with a yes in the dialog
REFUSED = {"sudo", "su", "doas", "pkexec", "mkfs", "fdisk", "parted", "dd", "shred", "wipefs",
           "cryptsetup", "passwd", "chpasswd", "visudo", "crontab", "ssh", "scp", "sftp", "nc", "ncat",
           "curl", "wget", "systemd-run", "at", "eval", "exec", "show-password", "--show-secrets"}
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
    command = re.sub(r"(?<![\w/~.-])~(?=/|\s|$)", HOME, command)   # ~ and ~/x are plain paths, no shell needed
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
    def pathlike(v):   # search words like "token" are fine; paths to secrets are not
        return "/" in v or v.startswith(".") or bool(re.search(r"\.(pem|key|p12|pfx|kdbx|env)$|^id_(rsa|ed25519|ecdsa)", v))
    vals = [a.split("=", 1)[-1] for a in argv[1:]]
    secret = next((v for v in vals if pathlike(v) and SECRET.search(v)), None)
    nm_secret = prog == "nmcli" and any(re.fullmatch(r"--?s(h(o(w(-(s(e(c(r(e(t(s)?)?)?)?)?)?)?)?)?)?)?", x) or
                                        x.startswith("--show-s") for x in argv[1:])
    if secret is not None or nm_secret or any(x.endswith("show-password") for x in argv):
        return Decision("refuse", "reads keys, passwords or tokens; the voice window never shows those to the model")
    pos = [a for a in argv[1:] if not a.startswith("-")]
    if prog == "nmcli":
        rest, i = argv[1:], 0
        while i < len(rest) and rest[i].startswith("-"):
            i += 2 if rest[i] in ("-f", "--fields", "-c", "--colors", "-e", "--escape") else 1
        obj = rest[i] if i < len(rest) else None
        verb = rest[i + 1] if i + 1 < len(rest) else None
        full = {"g": "general", "gen": "general", "d": "device", "dev": "device", "c": "connection", "con": "connection",
                "r": "radio"}
        obj = full.get(obj, obj)
        tail = rest[i + 2:]
        ok = (obj, verb) in NMCLI_OK and (verb != "wifi" or tail[:1] in ([], ["list"])) and \
            (obj not in ("radio", "general") or not tail)
        if obj is None or not ok:
            return Decision("ask", f"nmcli {obj or ''} {verb or ''} may change the network", argv, True)
        return Decision("run", "read-only command", argv, False)
    if prog == "ip":
        opts = [a for a in argv[1:] if a.startswith("-")]
        if any(o not in ("-br", "-brief", "-4", "-6", "-c", "-color", "-s", "-stats", "-d", "-details", "-j", "-json",
                         "-p", "-pretty") for o in opts) \
                or not pos or pos[0] not in IP_OBJECTS or (len(pos) > 1 and pos[1] not in ("show", "list", "dev")):
            return Decision("ask", "ip may change the network", argv, True)
        return Decision("run", "read-only command", argv, False)
    if any(v.startswith("/dev/") for v in vals):
        return Decision("ask", "reads a device", argv, False)
    if prog == "ps" and any(not x.startswith("-") and "e" in x for x in argv[1:]):
        return Decision("ask", "ps e shows the environment of processes (may hold tokens)", argv, False)
    if prog in ("hostname", "date") and pos:
        if prog == "hostname" or not all(x.startswith("+") for x in pos):
            return Decision("ask", f"{prog} with an argument changes the system", argv, True)
    if prog == "git" and len(argv) > 1 and argv[1] == "stash" and pos[1:2] != ["list"]:
        return Decision("ask", "git stash changes the working tree", argv, True)
    if prog == "git" and len(argv) > 1 and argv[1].startswith("-"):
        return Decision("ask", "git options before the subcommand may change what git does", argv, True)
    if prog in SUBCOMMANDS:
        if prog == "systemctl":
            sub = next((a for a in argv[1:] if not a.startswith("-")), "list-units")
        elif prog == "pacman":
            sub = argv[1] if len(argv) > 1 else ""
        else:
            sub = pos[0] if pos else ""
        if sub not in SUBCOMMANDS[prog]:
            return Decision("ask", f"{prog} {sub} may change the system", argv, destructive or prog in DESTRUCTIVE)
    elif prog not in READ_ONLY:
        return Decision("ask", f"{prog} is not on the read-only list", argv, destructive)
    if prog == "git" and argv[1] in GIT_LISTING:
        extra = [a for a in argv[2:] if a not in GIT_LISTING[argv[1]]]
        if argv[1] == "remote" and len(argv) > 2 and argv[2] in ("show", "get-url"):
            extra = [a for a in argv[3:] if a.startswith("-")]
        if extra:
            return Decision("ask", f"git {argv[1]} {extra[0]} may change the repository", argv, True)
    longs, shorts = WRITING_FLAGS.get(prog, (set(), ""))
    for a in argv[1:]:
        name = a.split("=", 1)[0]
        if prog == "find":
            hit = name in longs
        elif name.startswith("--"):
            hit = any(l == name or (len(name) >= 3 and l.startswith(name)) for l in longs)
        elif name.startswith("-") and len(name) > 1:
            hit = any(ch in shorts for ch in name[1:])
        else:
            hit = False
        if hit:
            return Decision("ask", f"{prog} {name} changes things, runs another program or reads hidden files", argv, True)
    if prog == "uniq" and len(pos) > 1:
        return Decision("ask", "uniq with two files writes the second one", argv, True)
    if prog == "git":
        extra = ["--no-ext-diff", "--no-textconv"] if argv[1] in ("diff", "log", "show") else []
        argv = ["git", *GIT_SAFE, argv[1], *extra, *argv[2:]]   # a repository's own config cannot start programs
    return Decision("run", "read-only command", argv, False)
