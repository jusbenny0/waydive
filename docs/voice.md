# Voice control

## Voice window (`voice/`, built 21. 12. 2026, MVP)

A small always-on-top window, like Open Skydive's floating bar: you speak,
the speech is transcribed on this machine, and Claude Haiku drives the
desktop through the waydive MCP server. The window shows what it heard, every
tool call with its result, the answer, and has Stop (also Esc).

| Part | Choice | Why |
|---|---|---|
| Audio | `pw-record --raw --rate 16000 --channels 1 --format s16 -` (PipeWire) | no extra library; the window reads 100 ms chunks |
| End of speech | level-based endpointer (`voice_core.Endpointer`): noise floor from the first 0.3 s, speech 12 dB above it, end after 1.2 s of silence, at most 30 s, gives up after 8 s without speech | no model needed; the shortcut can also end it at once |
| Speech to text | faster-whisper `large-v3-turbo`, int8 on the CPU, `language="cs"` | measured: loads in 1.8 s, a 2–9 s utterance in 2.4–3.8 s, about 2.1 GB RAM; unloaded after 10 idle minutes. GPU (CUDA) would be faster but ctranslate2 needs CUDA 12 + cuDNN 9 and the system has CUDA 13 without cuDNN |
| Model | `claude -p --model claude-haiku-5-5` (Claude Code CLI, the user's own login, no API key) | stream-json output gives each tool call live; `--resume` continues the conversation for 5 minutes |
| Tools | `--mcp-config` with only waydive, `--strict-mcp-config`, `--tools ""` (no shell, no file edits), `--allowedTools mcp__waydive` | the window can do nothing but what waydive allows; waydive's own confirmations (terminal, passwords, deleting …) still ask the human |
| UI | PyQt6 (system package), `WindowStaysOnTopHint`, app id `waydive-voice` | already installed; no Kirigami/QML build |
| Shortcut | `waydive-voice --toggle` (single instance over a local socket): listen → finish listening → stop the task | KDE global shortcuts fire on press only, hence the toggle |

Focus: waydive acts on the *active* window. The window remembers the last
active window that is not its own (kdotool, every 0.7 s) and, if it took the
focus itself (a click on Mluv, typing), gives it back before Haiku starts.
The system prompt also tells Haiku never to touch the 'Waydive hlas' window.

Open Skydive (Valen-Team/open-skydive, read 21. 12.) does the same loop with
its own vision model, a blue virtual pointer and approval modes; ideas taken:
floating bar, Esc to stop, local speech, transcript and actions visible.
Not taken: screenshots for every step (waydive reads the accessibility tree).

### Use

```sh
voice/install.sh                      # venv + faster-whisper, ~/.local/bin/waydive-voice, menu entry
voice/install.sh --shortcut Meta+Alt+V   # also writes the KDE shortcut (applies after re-login)
waydive-voice                         # open and listen
waydive-voice --say "otevři Stažené"  # typed command (also: type into the window)
WAYDIVE_DRY_RUN=1 waydive-voice       # tools see the desktop but change nothing
```

Log: `~/.local/state/waydive-voice/log.txt` (local only). Audio is never
saved or sent; the transcript and what the tools read go to Claude.

### Checked (21. 12., offscreen window, no microphone)

* `--say` → Haiku → answer in 0.9 s; with a waydive tool (`list_apps`, dry
  run) 1.9 s, tool call and result shown in the log.
* Empty or silent audio reports "Přepis je prázdný"; 12 unit tests
  (`python3 -m unittest voice/test_voice_core.py`).
* Microphone path with a fake `pw-record` (silence, a tone, silence, raw
  s16 in real time): the endpointer ended the recording and the audio reached
  the transcriber (a tone gives an empty transcript, as it should).
* Stop during a running tool call (stub MCP server whose tool sleeps 60 s):
  `claude` and the MCP server end, the window is ready again; Stop while
  transcribing drops the transcript instead of acting on it.
* Not checked yet: a real microphone and Czech accuracy live, the window on
  the real desktop (theme, always on top), giving the focus back, `install.sh`
  and the shortcut.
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
