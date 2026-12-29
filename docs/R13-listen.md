# One push-to-talk turn on Linux x86-64

Pipe raw signed 16-bit little-endian mono PCM at 16 kHz to the listener. Close the writer on key release. Stop capture on a broken pipe too: Silero can end a turn and close stdin **before** Parakeet returns the result. Drain stdout and wait for the exit status in either case. Cancel by terminating and reaping the child.

```sh
"$ROOT/bin/jarvis-listen" "$ROOT/models" 4
```

Success returns one UTF-8 JSON line with `text`, `samples` and `stt_ms`. `samples` counts input samples processed, including initial silence and the endpoint pause, excluding padding. `stt_ms` measures wall time from the start of GGUF verification through model loading and decoding, excluding VAD and capture. Silence yields empty text and zero STT time without opening the GGUF. Treat nonzero status as failure; the listener emits no diagnostics containing paths, transcripts or audio. Do not log stdout. Audio stays in process memory; there is no microphone, network or recording code in the listener.

## External recognizers

For [a named listener](R13.md#switch-recognizers), implement the same one-turn protocol:

```text
ROOT/bin/jarvis-listen-ID MODELS THREADS [THRESHOLD_PERCENT PRE_ROLL_MS PAUSE_MS]
```

`MODELS` is `ROOT/models`. Read the PCM described above until EOF, an endpoint or the 30-second limit. Close stdin at an early endpoint. Emit exactly one final UTF-8 JSON object (at most 16 KiB including newline), then exit successfully. Example for one second of input:

```json
{"text":"Проверка","samples":16000,"stt_ms":82}
```

Keep partial results and diagnostics off stdout: output ends capture. Do not retain or forward audio or text. Check the model before use. Exit nonzero on failure. Use a single foreground process; if adapting a CLI via a launcher, replace the launcher with `exec` so cancellation stops the recognizer. The controller supplies only `PATH=/usr/bin:/bin` and `LANG=C.UTF-8` in the environment. Configure engine-specific options on the recognizer side. `--repeat` below is specific to the default helper, not required by the interface.

## Tune and measure

```text
jarvis-listen MODELS THREADS [THRESHOLD_PERCENT PRE_ROLL_MS PAUSE_MS] [--repeat N]
```

- `THREADS` is `1`, `2`, `4` or `8` for Parakeet. Silero uses one CPU thread.
- Pass the three integer VAD settings together. Defaults: `50 256 640`. Lower the threshold (1–99%) for quiet voices; increase pre-roll (0–2000 ms) if the first syllable is clipped; increase the pause (32–5000 ms) if hesitations end a turn.
- Silero evaluates 512 samples at a time with 64 samples of context. After speech starts, consecutive frames below threshold end the turn once the pause is reached (32 ms resolution). EOF flushes a partial frame. The hard limit is 480000 samples, **not** a wall-clock timeout: a stalled input needs cancellation by the caller. Parakeet recognizes the whole selected utterance once, not partial words.
- For measurements only, append `--repeat 2` (range 1–20). This produces one JSON line per pass over the **same** in-memory audio, reusing the same ASR session. Only the first pass includes model verification and startup; OS file caches may already be warm. Leave the flag off for the desktop protocol.

## Install the native helper

Run `bash native/listen/build.sh "$ROOT"` from the repository root in an authorized build environment. Requires Bash, CMake ≥3.21, Ninja, C++17, curl, tar, coreutils, OpenSSL 3 development files and nlohmann-json. Keep `bin/jarvis-listen`, `lib/jarvis-listen/` and `share/licenses/jarvis-listen/` together. The runtime needs Linux `/proc`, glibc, libcrypto 3 and the compiler runtime. The build downloads [transcribe.cpp v0.6.0](https://github.com/handy-computer/transcribe.cpp/tree/fcdf11ce393741db1bf7a84c9d3b6d74c6684866) (MIT, static CPU build with vendored ggml) and [ONNX Runtime 1.22.0](https://github.com/microsoft/onnxruntime/releases/tag/v1.22.0) (MIT, Linux x64 CPU archive, [SHA-256 pin](https://github.com/xmake-io/xmake-repo/blob/dev/packages/o/onnxruntime/xmake.lua)). The build does not install weights.

Use these exact regular files under a trusted, owner-controlled root. The helper checks file size and SHA-256 before each model load. Do not modify a file in place while it is mapped. No alternate model or precision is accepted.

| Path relative to ROOT | Bytes | SHA-256 |
|---|---:|---|
| [`models/parakeet-ultra-Q4_K_M.gguf`](https://huggingface.co/handy-computer/parakeet-ultra-gguf/resolve/a1539be1b849ea7463b88343e5277b373d0c4ea9/parakeet-ultra-Q4_K_M.gguf) | 486280096 | `c69b7a5f9071a7afd8a1818ef7ae542c386c4b01ed0cac380c19a99947646bf9` |
| [`models/silero_vad.onnx`](https://raw.githubusercontent.com/snakers4/silero-vad/5cd7945676eb32225748052e2e6a0580e4686a08/src/silero_vad/data/silero_vad.onnx) | 2327524 | `1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3` |

Parakeet Ultra: NVIDIA Parakeet TDT 0.6B v3, post-trained by [Moondream](https://huggingface.co/moondream/parakeet-ultra/tree/73175eb7aeb0d82f1e2a6b53b3aabc10a90bcd0b), converted to GGUF and quantized by [handy-computer](https://huggingface.co/handy-computer/parakeet-ultra-gguf/tree/a1539be1b849ea7463b88343e5277b373d0c4ea9). Preserve attribution, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), the [conversion notice](https://huggingface.co/handy-computer/parakeet-ultra-gguf/blob/a1539be1b849ea7463b88343e5277b373d0c4ea9/NOTICE) and identify further changes if sharing. See the [GGUF provenance record](https://voxtype.io/docs/models/parakeet-ultra) and [pinned LFS pointer](https://huggingface.co/handy-computer/parakeet-ultra-gguf/raw/a1539be1b849ea7463b88343e5277b373d0c4ea9/parakeet-ultra-Q4_K_M.gguf). Silero VAD v6.2.3: Silero Team, [MIT](https://github.com/snakers4/silero-vad/blob/5cd7945676eb32225748052e2e6a0580e4686a08/LICENSE); retain the copyright and license notice.

## Disposable integration check

On a GitHub-hosted Ubuntu x64 runner, run `bash tests/fixtures/r13_listen.sh`. It installs build prerequisites, Python 3, eSpeak NG and SoX, checks the upstream LFS object ID and both downloads, builds the helper and tests generated English and Russian speech in memory. It checks PTT release, endpoint with stdin held open, configurable pause, silence, malformed input, model rejection and repeated CPU inference. eSpeak NG is only a test signal generator. These checks do not measure conversational WER or laptop latency.

After success, **the next step of the same job** can run `"$R13_LISTEN_ROOT/bin/jarvis-listen" "$R13_LISTEN_ROOT/models" 2` with its own PCM pipe. The directory lives under `RUNNER_TEMP`; do not cache it or upload it as an artifact.
