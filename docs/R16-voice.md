# Dictation and speech in the web panel

Open **Голос** to select a server recognizer and a synthetic voice. Use **Послушать пример** to hear the selection. Choices apply to this page until reload. They never change desktop `voice.json` or enable the server microphone.

- In chat, click **Диктовать**, confirm which server helper will receive the recording and grant browser microphone permission. Speak after the recording indicator appears. **Завершить** stops recording and sends it for transcription; recording also ends at 30 seconds. Press **Esc** or leave the view during recording to discard it. Review the text appended to your current draft. Only the normal chat send action submits it to the configured chat provider.
- Expand **JARVIS** above a reply and click **Озвучить** to send its text to the server speaker and hear it in the browser. **Остановить** stops playback and prevents later fragments from being requested. A request already in flight may finish on the server.

Use a trusted HTTPS origin or localhost with microphone access enabled. The browser needs MediaRecorder, Web Audio and support for decoding its own recordings. Neither operation uses a server sound device. The voice handlers do not persist audio, text or transcripts. Once sent, dictated text follows [chat history settings](R20.md). Keep request and response bodies out of proxy logs.

## Server setup

For `web/server.py --state STATE`, `ROOT` means `STATE/core`. Install only trusted offline helpers and verified weights there. The Compose installer copies the release helpers into a new workspace without weights. With no existing `ROOT/models`, the **Установить модели** button offers Parakeet Ultra, Silero VAD and Supertonic 3 together. Read their linked licenses before confirming. The server requires 2 GiB free and downloads from the pinned upstream revisions below. It checks lengths, Parakeet/Silero digests and Supertonic LFS digests before publishing the directory. It does not merge or replace existing installations. If a download is interrupted, check **Голос** before retrying. It never accepts executable paths or URLs from the browser. Helpers run as the workspace owner, **not in a sandbox**. That owner is responsible for preventing forwarding or retention by custom helpers.

- **Dictation:** install [Silero and Parakeet](R13-listen.md) or an [alternate listener](R13.md#switch-recognizers). The selector lists `ROOT/bin/jarvis-listen` and `jarvis-listen-ID`, where `ID` is 1–64 ASCII letters, digits, hyphens or underscores. There is no fallback to another listener.
- **Playback:** follow the [Supertonic 3 installation, license and verification steps](R13-speak.md). Install `ROOT/bin/jarvis-speak`, the runtime libraries, ONNX assets and the desired `ROOT/models/voice_styles/{F1…F5,M1…M5}.json` files. Identify shared speech as synthetic.

Keep `ROOT` private (0700). The helper directory, executables, model and style directories and style files must be owner-controlled, without symlinks or group/other write permission. Discovery checks names and permissions, not model integrity or runtime readiness. Reopen **Голос** after installation. If `voice.json` exists, the normal [desktop validation](R13.md) applies, including owner-only permissions. The panel uses its thread count, VAD and synthesis steps, and offers its listener and style as defaults. Without it, the panel uses two threads, the default listener and the first installed style. A missing configured choice requires explicit reselection.

## Panel API

`jarvis panel-api ROOT SECRETS` accepts one JSON request on stdin. Each operation below uses the panel's standard `ok` or `error` envelope. Both PCM formats are mono signed 16-bit little-endian bytes encoded as hex.

| Operation | `data` | Success payload |
| --- | --- | --- |
| `voice.status` | `{}` | `listeners` (empty ID denotes the default helper), `stt`, `speaker`, `styles`, `style` |
| `voice.transcribe` | `{"stt":"cpu","pcm":"3300…"}` | `{"text":"…"}`; input 16 kHz, at most 480,000 samples |
| `voice.speak` | `{"style":"M3","text":"Привет"}` | `{"pcm":"…"}`; output 44.1 kHz, at most 30 seconds |

Each helper call takes the exclusive R13 foreground lease and has a 45-second deadline. A busy workspace returns `voice_busy`. A silent utterance returns `voice_no_speech`. The listener can stop at the first speech endpoint. Playback requests up to 64 fragments of at most 240 Unicode scalar values each, one at a time; each loads its own speaker session. Cyrillic selects Russian, otherwise English.

`tests/r16_voice.rs` exercises the panel CLI with disposable protocol peers, not model quality or browser hardware. For browser acceptance, use synthetic input in a secure test context: verify a cancelled recording sends no audio, a completed recording appends to an existing draft without a chat request, and stopping speech prevents further fragments.
