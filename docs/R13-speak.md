# Local speech output with Supertonic 3

Install the speaker alongside [the listener](R13-listen.md) in the same private workspace. They use separate ONNX Runtime directories. The voice controller starts one speaker on the first phrase, reuses its sessions for the rest of the answer and closes it at the end of the turn.

## Install on Linux x86-64

In an authorized build environment with Bash, g++ (C++17), nlohmann-json headers, curl, sed, tar and coreutils, run `bash native/speak/build.sh "$ROOT"` from the repository. Keep `bin/jarvis-speak` and `lib/jarvis-speak/` together. The build downloads [ONNX Runtime 1.23.2](https://github.com/microsoft/onnxruntime/releases/tag/v1.23.2) (MIT, checked archive) and the [Supertonic C++ helper](https://github.com/supertone-oss-archive/supertonic/tree/67175af735efeefda3d33751634ef997e272413d/cpp) (MIT). It bounds predicted duration before allocating latent tensors and installs license notices with the runtime.

Weights are separate. Review the [BigScience Open RAIL-M license and use restrictions](https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE) before using or distributing the model. The MIT license for the helper does not cover the weights. Identify the output as synthetic when sharing it.

Install these files from [the pinned Supertonic 3 revision](https://huggingface.co/supertone-oss-archive/supertonic-3/tree/aafc6e32416a594460b32413efc49d7fe4ce6d46) under `ROOT/models`, preserving the relative paths:

- `LICENSE`, `onnx/tts.json` and `onnx/unicode_indexer.json`;
- `onnx/duration_predictor.onnx`, `onnx/text_encoder.onnx`, `onnx/vector_estimator.onnx` and `onnx/vocoder.onnx`;
- `voice_styles/M1.json` through `M5.json` and `voice_styles/F1.json` through `F5.json` (only installed styles are usable).

Verify the revision, sizes and LFS SHA-256 values before use, as in the [disposable runner check](../tests/fixtures/r13_speak.sh). Treat the installed files as trusted and keep them private. The speaker does not fetch files or verify model provenance at runtime.

## Phrase protocol

`jarvis-speak MODELS THREADS STYLE [STEPS]` reads newline-terminated JSON, for example `{"lang":"ru","text":"Проверка Docker завершена."}`. Use 1, 2, 4 or 8 CPU threads and 1–32 synthesis steps (default 8). Each line accepts only `lang` (`ru`, `en` or `na`) and nonblank `text`, up to 240 Unicode scalar values and 4096 bytes for the whole line. Read each answer before sending the next phrase.

The four-byte little-endian prefix counts **bytes** of signed 16-bit mono PCM at 44.1 kHz, not samples. Each frame carries at most 30 seconds. Close stdin and check the exit code after the last frame. Do not send binary output to a terminal or log. A nonzero exit or truncated frame means synthesis failed.
