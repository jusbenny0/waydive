# Voice control: options (researched 20. 12. 2026)

Nothing here is installed or enabled yet.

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
