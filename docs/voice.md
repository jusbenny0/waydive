# Voice control

## Voice bar (`voice/`, 21. 12. 2026)

A bar at the top of the screen, modelled on OpenAI's Skydive for ChatGPT on
the Mac (requested by Adam): you speak, the speech is transcribed on this
machine, Claude Haiku drives the desktop through waydive, a visible Waydive
cursor flies to every click, the answer is spoken aloud, and the moment you
move the mouse or type, Waydive stops and waits (Cancel / Continue).

![bar states](img/voice-bar-states.png)

![Waydive cursor](img/voice-cursor.gif)

| Part | Choice | Why / measured |
|---|---|---|
| Bar | `skin.TopBar`, a wlr-layer-shell surface (top layer, anchored top, no keyboard focus) through LayerShellQt called with ctypes (`layer_shell.py`) | never steals the focus from the window Waydive works in; checked in a nested, isolated KWin (`kwin_wayland --virtual`, own runtime dir and D-Bus): 3 layer surfaces, bar at the top centre |
| States | listening ("Listening…", a ring on the mic follows your voice), transcribing, working (current tool), speaking, done, error, paused | hides 8 s after idle or done (an error stays); the shortcut brings it back; a click on the text opens the log panel |
| Waydive cursor | `skin.CursorDriver` + one click-through overlay per screen (layer-shell overlay). Motion v2 (default, `cursor_path_v2.py` / `cursor_paint_v2.py`, see `CURSOR-MOTION-V2.md`): one cubic B-spline per flight (no kinks), smootherstep timing, a flourish only on 360–1100 px moves and about one in eight, never twice in a row; comet trail of the last 0.34 s; ripple 5 → 34 px in 0.62 s; pause greys it softly and eases the flight to a stop. `WAYDIVE_CURSOR_STYLE=v1` brings back the old motion | plain moves ≤ 0.58 s, flourishes ≤ 1.15 s, ends exactly on the target (unit tested, 288 random paths). Typing, keys and scrolling do not wait. `WAYDIVE_CURSOR=off` removes it (actions still wait while you have the mouse) |
| Presence | waydive (`presence.rs`, env `WAYDIVE_PRESENCE_SOCK`) sends one JSON line before every input (after the safety check, also in a dry run) and waits for `go` / `cancel` | the cursor flies first, then `go`; while paused the answer waits; Stop answers `cancel` and the action is not done. Without the socket nothing waits (other uses of waydive unchanged) |
| User first | an action held while paused is not done after Continue: waydive gets `cancel` ("the screen may have changed: observe again") and the model looks again, so nothing lands in a window the user opened meanwhile. `input_watch.py` reads `/dev/input/event*` (user in group `input`), counts key/button presses and pointer movement over ~30 px in 0.5 s; waydive's own virtual device is skipped by name; no key codes are kept | checked 21. 12. on this computer: real input activity paused a running task and the click waited. Approving a zenity dialog also counts as activity, so the task pauses after it |
| Speech to text | faster-whisper `base.en`, int8, CPU, English (Adam, 21. 12.); `WAYDIVE_STT_MODEL=large-v3-turbo` as an optional fallback | base.en: 5.5 s of speech in 0.44 s, model 145 MB, ~510 MB for the whole process; large-v3-turbo: 3.5 s, ~2.1 GB. Transcription through the Claude subscription is not possible in a supported way: Claude Code's dictation uses an undocumented websocket with its own OAuth login, and `claude -p` / the API take no audio |
| Spoken answer | piper 1.9 (`piper-tts` in the venv) with `en_US-lessac-high` → `pw-play` | 0.6 s to synthesize 5.5 s of speech; Whisper transcribed it back word for word (ryan-high misheard "PDF"). Mute button; Stop or a new command cuts it |
| Model | `claude -p --model claude-haiku-5-5` (the user's Claude Code login) | `--tools ""` (no built-in shell or file edits), `--strict-mcp-config`, allowed: `mcp__waydive`, `mcp__waydive-shell` |
| Terminal | `shell_mcp.py`, tool `run_command`, policy `shell_policy.py` | read-only commands (ls, df, free, git status/log, pacman -Q, journalctl, find without -delete/-exec …) run at once; anything else asks in a zenity dialog (default No, 60 s = No, marked when it may delete or change data); sudo, su, dd, mkfs, curl, wget, ssh … are refused; 30 s limit, 4000 characters of output, local log `shell.log`. After the review of 22. 12.: commands with subcommands (git, pactl, wpctl, nmcli, ip, systemctl …) pass only from an allowlist; flags are checked bundled, attached and abbreviated (`sort -uo.x`, `--out=`); git options before the subcommand ask, and git runs with fsmonitor, hooks and external diff off; `grep -r`, `rg --hidden`, `printenv`, `kdotool` ask; keys, tokens, passwords and browser data (`.ssh`, `.gnupg`, keyrings, `.env`, `*token*`, browser profiles …) are refused, also through links or the working folder. Commands that run without asking run in a bubblewrap sandbox: read-only root, own empty /tmp, no network, clean environment, and the folders and files with keys, tokens, browser and chat data and shell history are hidden (also from recursive search). Output stops at 16 KB, memory at 2 GB. Each command waits like a click while the user has the mouse; if the bar does not answer, the command is not run. Output in `C.UTF-8` with ISO dates. In a dry run read-only commands still run; the rest says NOT RUN |
| Dialogs | waydive refuses any action in a confirmation dialog (zenity, "Confirm action", "Waydive: confirm …", older "Waydive: potvrď …") | so the model cannot answer its own confirmation |
| Accessibility | at start the bar switches the AT-SPI bus on (`org.a11y.Status IsEnabled`) if it is off and switches it back off when it quits (also on Ctrl+C, `kill`, logout); apps it starts never inherit `NO_AT_BRIDGE` | waydive reads windows through AT-SPI; with it off, apps were invisible to the tree |

### Use

```sh
voice/install.sh                         # everything: checks, waydive build if missing, venv, base.en, voice, menu entry, Meta+Alt+V
voice/install.sh --shortcut Meta+Shift+Space   # another key (set at once, also on a re-run)
voice/install.sh --no-shortcut
waydive-voice                            # show the bar and listen
waydive-voice --toggle                   # for the shortcut: listen / finish listening / stop
waydive-voice --say "open Downloads"     # typed command
waydive-voice --panel                    # the log panel (also: click the bar)
WAYDIVE_DRY_RUN=1 waydive-voice          # tools see the desktop but change nothing
WAYDIVE_SCREEN=eDP-1                     # bar and cursor on one output (else all outputs)
WAYDIVE_MIC=<source> WAYDIVE_SPEAKER=<sink>   # other mic / speaker; WAYDIVE_MIC=<sink>.monitor records what a sink plays
WAYDIVE_CURSOR_TRACE=file                # one line per cursor frame (time, position) to check smoothness
```

Logs stay local: `~/.local/state/waydive-voice/log.txt` and `shell.log`.
Audio is never saved or sent; the transcript and what the tools read go to Claude.

### Checked (21. 12.)

* Offscreen: `--say` → Haiku → answer in 0.9–1.9 s; `run_command` (`df -h /home`)
  and `list_apps` in one task; Stop during a tool call ends `claude` and the
  MCP server; Stop while transcribing drops the transcript.
* Presence end to end with a stub server: `go` after the flight (0.5 s),
  pause → the click waits → Continue → `go`; Stop while paused → `cancel`,
  nothing done.
* Microphone path with a fake `pw-record`; TTS round trip through whisper
  (synthesis to a WAV only: playing it through `pw-play` not heard yet).
* Layer-shell bar and overlays in an isolated nested KWin with two outputs.
* Unit tests: voice_core 13, cursor_path 6, input_watch 5, shell 6; Rust 88.
* Overlays are click-through: the Wayland log shows an empty input region on
  both overlay surfaces; the bar keeps its input.
* Not checked live yet: the bar and cursor on Adam's real desktop, a real
  microphone and Czech accuracy, the KDE shortcut, `install.sh` from scratch.
* All waydive tools are allowed without a step between transcript and action
  (waydive still asks for risky ones); a misheard sentence runs as heard.

## Options (researched 20. 12. 2026)

| Option | How it works | Runs where | Czech | Cost | Fit |
|---|---|---|---|---|---|
| **Claude Code `/voice`** | dictation into the prompt (push-to-talk on space, optional auto-submit); Claude then calls the MCP tools as usual | Anthropic cloud | yes (`cs`) | included in a claude.ai subscription, not with an API key | easiest with Claude; audio leaves the machine |
| Claude app voice mode | spoken conversation in the Claude app (mobile, desktop, web) | cloud | beta | all plans; voice tasks Pro+ | not documented for MCP or Linux |
| Wispr Flow | dictates into the focused text field (clipboard / input method); Linux incl. KDE Wayland since 16. 12. 2026; has a REST API | cloud | yes | free tier with a weekly limit, Pro $15/month | works, but cloud and paid for heavy use; adds nothing over `/voice` |
| **whisper.cpp (local)** | push-to-talk hotkey → `pw-record` → `whisper-cli -l cs` → text into `waydive-run` | own GPU | good (large-v3-turbo) | free | **recommended**: private, offline, matches the local-model path |
| Parakeet TDT 0.6B v3 | NVIDIA NeMo, 25 languages incl. Czech (FLEURS cs WER 11 %) | own GPU | yes | free (CC-BY-4.0) | alternative if whisper is too slow; needs PyTorch |

## Recommendation

* With Claude: use `/voice` in Claude Code, nothing to build.
* Local and private: whisper.cpp + large-v3-turbo, Czech, on the RTX 4060.
  Arch has `whisper-cpp` in `extra` (CUDA support of that package unverified;
  AUR `whisper.cpp-cuda` or a build with `-DGGML_CUDA=1`). Latency and Czech
  accuracy on this GPU are **not measured yet**. VRAM: Qwen3-VL-4B uses
  6.6 of 8 GB, so the turbo model may not fit next to it; small/medium or
  unloading between steps may be needed (to measure).

## Planned shape (`waydive listen`, not implemented)

1. KDE shortcut (System Settings → Shortcuts → Add new → Command) runs a
   toggle script: first press starts `pw-record --rate 16000 --channels 1`,
   second press stops it. KDE shortcuts fire on press only, hence the toggle.
   Known KDE bugs: delayed command start on Wayland (bug 474469), changes
   applied after re-login (484506), `%` doubled (511564).
2. Transcribe with `whisper-cli -m ggml-large-v3-turbo.bin -l cs`.
3. Show the transcript in a notification and pass it to `waydive-run`; the
   usual confirmations still apply.

Sources: code.claude.com/docs/en/voice-dictation,
support.claude.com/en/articles/11101966-use-voice-mode,
wisprflow.ai/post/flow-on-linux, wisprflow.ai/pricing,
archlinux.org/packages/?q=whisper,
huggingface.co/openai/whisper-large-v3-turbo,
huggingface.co/nvidia/parakeet-tdt-0.6b-v3.

## Bar look (design v3, Adam 21. 12.)

- Accent pink `#FF6FAE` (text on it `#2B0A1A`); surface `#16171A` at 96 %; font Inter.
- Bar 880 × 88 px at the top centre, text 20 px, buttons 56 px. Text is never cut: it wraps and the bar grows
  downward by 28 px per line (lines 1–2 end before the buttons, later lines run under them). The buttons stay on
  the first row. Above screen height − 24 px the newest lines stay visible.
- Agent cursor: the icon set's `cursor` glyph at 44 px in the accent with a white outline and a "Waydive" tag;
  grey with "Paused" while the user has the mouse. Motion, trail and ripple: see the Waydive cursor row above (v2).
- Icons come from one set at a time: `voice/icons/<set>/` with the files `mic`, `speaker`, `speaker-muted`,
  `stop`, `pause`, `cursor`, `check`, `warning`, `chevron-down` (`.svg`). Choose with `WAYDIVE_ICONS=<set>`
  (default `tabler`: Tabler Icons outline, MIT, Adam's pick; the overlay cursor uses Tabler's filled `pointer` as `agent-cursor.svg`, hotspot 3.3/24). Bundled, each with its licence: tabler (MIT), phosphor (MIT), material-symbols-rounded (Apache-2.0),
  fluent-filled (MIT), tabler-filled (MIT), iconoir (MIT), heroicons-solid (MIT), lucide (ISC). A missing file falls
  back to phosphor. Cursor hotspot measured for tabler and phosphor; other sets use 13 % of the box. Tabler has no filled speaker icons, so a filled Tabler set would be mixed: the default is the all-outline one.
- `WAYDIVE_SCREEN=eDP-1` keeps the bar and the agent cursor on one output (checked live on eDP-1 on 21. 12.: bar at the top centre, cursor flight, click, pause, wrapped answer with time; a real dry-run question answered in 1.8 s).
- The bar's height eases in 160 ms (OutCubic) when the text grows or shrinks. While the answer is read aloud a ring around
  the speaker button follows the loudness of the voice (RMS per 20 ms of the piper audio, synced to `pw-play`).
- The step number and the time ("Step 2", "16.4 s") never break inside.

### Checked 22. 12.

* `install.sh` from scratch with an empty HOME and a fresh worktree: 14 s with the pip cache (venv, base.en, lessac-high,
  link, menu entry); the installed app answered a question in 1.5 s. On this computer the shortcut Meta+Alt+V is active
  in kglobalaccel without re-login; a re-run with another key changes it. A missing `kdotool` stops with a list.
* Whole chain without a real mic: a spoken WAV played into a virtual PipeWire sink, recorded by the app
  (`WAYDIVE_MIC=wdvmic.monitor`) → base.en "How much free disk space do I have?" (0.3 s) → Haiku → `df -h /home`
  → answer spoken into a second virtual sink; whisper heard the spoken answer back word for word. 1.8 s from transcript to answer.
* Cursor timing in an isolated nested KWin (2048 × 1280): 60 fps ticks, median 16.0 ms, p95 16.8 ms, paint ≤ 5 ms;
  one or two stalls of 40–170 ms per 22 s run in the software-rendered virtual compositor (not in paint). Within flights
  the speed changes smoothly (largest frame-to-frame change of acceleration 1.5–4 % of peak speed). This measures the
  paint loop, not what the real screen presents.
* Live on the real desktop (DP-1, 1920 × 1080 at 1.25, Haiku, real actions, spoken answer into a virtual sink):
  open KWrite 2.9 s; new document + Czech sentence with diacritics 5.3 s; turn Show Line Numbers off, check, back on
  8.2 s (left the View menu open, closed afterwards); Firefox in its own temporary profile → example.com → "Learn more"
  34.7 s (the page body was not in the accessibility tree, so it clicked from a screenshot); pause by moving a test
  mouse during a task: the held `type_text` was cancelled, the model observed again and redid it, 12.9 s.
  One miss: "open File, then Edit menu" opened File but not Edit after another app's window took the focus.
* Two bugs found live and fixed: typing into a Qt app through an element put garbage after Czech text (AT-SPI
  InsertText length is characters for Qt, bytes for GTK; checked in KWrite and in a GTK entry), and the cursor
  jumped instead of flying when an action came after an idle pause (the first tick got the whole pause as its step).
  After the fix the live trace shows animated flights, 60 fps ticks (median 16.0 ms, p95 16.8 ms).
* Focus: after `kdotool windowactivate` KWin can report the window active while no surface has keyboard focus
  (no `wl_keyboard.enter`, no AT-SPI `active`); the first real click fixes it. Typing by element (AT-SPI) is not
  affected; key presses without a click first could go nowhere. Not fixed in code.
* Screenshots are capped (after a test loop of `spectacle` grew to 7.7 GB and the desktop ran out of memory): each
  capture runs as `systemd-run --user --scope -p MemoryMax=1500M -p MemorySwapMax=0 timeout -k 2 10 spectacle …`,
  and none is taken when less than 2 GB of memory is available.
* Keyboard focus (fix for the case above): before keys or paste without a target element, waydive asks AT-SPI whether
  the active window's frame is `active`. If not, it clicks the middle of the title bar once and checks again; if
  there is no title bar or it still has no keyboard, the action is refused and nothing is typed. `observe` says
  when the window has no keyboard. Covered by unit tests; not yet checked live.
* The model is told to go back with `focus_window` when another window comes to the front mid-task, and to close
  menus it opened before it finishes (prompt and MCP guide; not yet checked live).
* Bar (K8): paused reads "Paused · You have the mouse", speaking shows the speaker icon on the left like working,
  and done/error have no Stop button (nothing to stop).
