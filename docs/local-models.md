# Local vision model on RTX 4060 Laptop (8 GB)

Goal: decide or ground GUI actions on the own GPU, with no screen content
leaving the machine. Status (17. 12.): Qwen3-VL-4B-Instruct installed via
Ollama and checked offline with `waydive-bench synthetic` (grounding 15/15 at
0.29 s, tree decisions 5/5 at 0.17 s, warm); live desktop runs pending. See
[benchmark.md](benchmark.md).

Budget: the GPU has 8 GB, of which about 1.5 GB was already used by the
desktop when measured, so plan for **≈6.5 GB** for weights + KV cache +
vision encoder.

## Candidates (checked December 2026)

| Model | Size (Q4) | Grounding (ScreenSpot-Pro) | License | Coordinates | Runtime | Verdict |
|---|---|---|---|---|---|---|
| **Qwen3-VL-4B-Instruct** | 3.3 GB (Ollama Q4_K_M) | ≈55 % (reported) | Apache-2.0 (HF card) | 0–1000 grid per Qwen docs (not on the card; the grounding benchmark checks it) | Ollama `qwen3-vl:4b-instruct-q4_K_M` (Ollama ≥ 0.12.7) | **first choice**: fits easily, strongest small model found, also reads text so it can do tree mode |
| UI-TARS-1.5-7B | ≈4.7 GB + mmproj | 49.6 % (official) | Apache-2.0 (verify on the HF card) | absolute px of the `smart_resize`d image | llama.cpp `llama-server` with GGUF + mmproj | second: purpose-built GUI agent, but tight on VRAM and community GGUFs of older UI-TARS were reported broken |
| Holo1.5-7B / 3B | 7B ≈4.7 GB | ≈52–58 % (7B, sources disagree) | verify (3B may be research-only) | Qwen-style | vLLM / transformers | later, if the two above disappoint |
| UI-Venus-1.5-2B | ≈1.5 GB | ≈57.7 % (reported) | verify | verify | transformers / vLLM | interesting for speed, license and runtime support unverified |
| OmniParser v2 | detector + captioner | n/a (parser, not a decider) | `icon_detect` AGPL-3.0; `icon_detect_v3` + caption MIT | boxes | Python | skip: AT-SPI already gives elements and boxes; only the MIT v3 detector would be acceptable for an open-source release |
| Qwen3.5-9B (general) | ≈5.6 GB | n/a | Apache-2.0 | verify | Ollama | general-purpose fallback, tight |

Numbers come from public leaderboards and model cards and differ between
sources; our own grounding benchmark replaces them once run.

Other sizes on Ollama: `qwen3-vl:2b-instruct-q4_K_M` (1.9 GB, fastest, try
for speed) and `qwen3-vl:8b-instruct-q4_K_M` (6.2 GB, likely too tight next to
the desktop's 1.5 GB). The untagged defaults (`qwen3-vl:4b`, `:8b`) point to
the *thinking* builds, which spend many tokens before answering.

## Pitfalls already handled in code

* **Coordinate conventions differ.** Profile `qwen-vl` maps 0–1000 to the
  sent image; profile `ui-tars` treats output as pixels of the image we send,
  which is pre-resized with the reference `smart_resize` (multiples of 28,
  ≤ 1280·28² px) so the runtime has no reason to resize it again. If a
  runtime still resizes (llama.cpp has image-token limits, Ollama caps around
  1 MP), every click shifts - the grounding benchmark detects that.
* **Screenshots are physical pixels** (×1.25); conversion back to logical
  global coordinates is one function: `geometry.image_point_to_global`.
* **Loopback only.** `LocalVLM` refuses endpoints that are not
  127.0.0.1/localhost/::1.

## Setup (to run by hand; nothing here was executed)

```bash
sudo pacman -S --needed ollama-cuda kate
sudo systemctl enable --now ollama        # or run `ollama serve` only when needed
ollama pull qwen3-vl:4b-instruct-q4_K_M   # 3.3 GB; NOT plain qwen3-vl:4b, which is the slow "thinking" build
```

Optional second model (UI-TARS-1.5-7B through llama.cpp, AUR):

```bash
yay -S llama.cpp-cuda   # AUR, review the PKGBUILD first
# download a Q4_K_M GGUF + mmproj of UI-TARS-1.5-7B from Hugging Face, then:
llama-server -m UI-TARS-1.5-7B-Q4_K_M.gguf --mmproj mmproj-UI-TARS-1.5-7B-f16.gguf \
  -ngl 99 -c 8192 --host 127.0.0.1 --port 8080
```

Note: vLLM / PyTorch wheels may lag behind the system Python 3.14; if needed
use a separate `uv venv --python 3.12` only for the runtime.

## Benchmark commands (run only on purpose, by hand)

```bash
waydive-bench check --base-url http://127.0.0.1:11434/v1
# 1) grounding only: one screenshot + AT-SPI tree, no clicks or keys
waydive-bench grounding --model qwen3-vl:4b-instruct-q4_K_M --profile qwen-vl --live
# 2) full tasks, tree mode (text) and vision mode (screenshot)
waydive-bench tasks --decider local --model qwen3-vl:4b-instruct-q4_K_M --profile qwen-vl --mode tree --live --repeat 3
waydive-bench tasks --decider local --model qwen3-vl:4b-instruct-q4_K_M --profile qwen-vl --mode vision --live --repeat 3
# UI-TARS through llama-server
waydive-bench grounding --model ui-tars --profile ui-tars --base-url http://127.0.0.1:8080/v1 --live
```

## Sources

- [Qwen3-VL tags in the Ollama library](https://ollama.com/library/qwen3-vl/tags)
- [Qwen3-VL-4B-Instruct model card](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct)
- [Qwen3-VL 2D grounding (0–1000 grid)](https://deepwiki.com/QwenLM/Qwen3-VL/5.2-spatial-understanding-and-2d-grounding)
- [UI-TARS-1.5-7B model card](https://huggingface.co/ByteDance-Seed/UI-TARS-1.5-7B)
- [UI-TARS-1.5-7B GGUF (community)](https://huggingface.co/Mungert/UI-TARS-1.5-7B-GGUF)
- [Report of broken GGUFs for older UI-TARS-7B-SFT](https://huggingface.co/bartowski/UI-TARS-7B-SFT-GGUF/discussions/1)
- [OmniParser v2 licenses](https://huggingface.co/microsoft/OmniParser-v2.0)
- [ScreenSpot-Pro leaderboard (SOTA2)](https://www.sota2.com/research/sota/gui-grounding-on-screenspot-pro)
- [Image token caps in llama.cpp and Ollama](https://dev.to/nivdvir/maxpixels-is-a-token-budget-in-disguise-and-the-right-cap-depends-on-the-size-of-what-youre-l0c)
