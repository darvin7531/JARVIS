# Measure the desktop voice helpers offline

Run this from the repository root on the target Linux host with Python 3 (standard library). Use your own existing recordings and a trusted installation of both native helpers and their models under the same `ROOT`. By default the benchmark runs [Silero VAD and Parakeet Ultra Q4_K_M](R13-listen.md) and Supertonic 3 sequentially. It does not start Core, an LLM, audio capture or playback. Python is only needed for the measurement tool.

```sh
python3 -I scripts/voice_bench.py "$ROOT" "$CORPUS/manifest.jsonl" F2
```

To measure `ROOT/bin/jarvis-listen-cpu`, append `cpu` after `F2`. Use the same [listener ID](R13.md#switch-recognizers) as in `voice.json`. The benchmark never reads that configuration: it uses the default listener when the ID is omitted and passes no VAD overrides. Record the selected ID with each report.

Choose one installed style `F1`–`F5` or `M1`–`M5` per run. Use the same host, power mode, background load, model revisions, helper build, style and corpus order for comparisons. Record those conditions and a private corpus version alongside the aggregate report. Keep inputs unchanged during the run: the tool reads one clip at a time and reopens the manifest for each thread count. Allow for two listener starts and one synthesizer start per clip per thread count.

## Prepare a private corpus

Keep it outside the checkout and CI. The directory (`0700`), manifest and clips (`0600`) must belong to the invoking user. Use regular files with no links. Supply one UTF-8 JSON object per line, with exactly these fields (illustrative schema, no recordings included):

```jsonl
{"pcm":"a.pcm","lang":"ru","text":"Который час?","terms":[]}
{"pcm":"b.pcm","lang":"en","text":"Check the CPU load.","terms":["CPU load"]}
{"pcm":"c.pcm","lang":"mixed","text":"Проверь Docker и PostgreSQL.","terms":["Docker","PostgreSQL"]}
```

- `pcm` is a filename in the manifest directory. Use one utterance per file, raw signed 16-bit little-endian PCM, 16,000 Hz mono, no header, nonempty, at most 30 seconds. Verify the source format yourself: raw PCM has no channel or rate metadata.
- `text` is the spoken reference, up to 240 Unicode code points with at least one word. It also drives TTS, independently of recognition errors. `lang` groups STT results. TTS uses `en` for English and `ru` for Russian and mixed phrases, keeping the whole phrase intact. The helper uses its default step count (8).
- `terms` lists distinct words or contiguous phrases present in that reference. Include short, long, noisy and quiet utterances and technical names. To evaluate the five-second target, run a separate manifest of five-second turns and check the consumed durations and empty counts.

Only trust helpers you control: they receive the clip or reference via stdin. The script discards synthesized PCM and child diagnostics, writes no files and prints one aggregate JSON object on success. Paths are command arguments visible to the OS; keep secrets out of filenames. On invalid input, protocol failure, nonzero helper exit or timeout (120 seconds per child), it exits unsuccessfully with `voice_bench: measurement failed` and no partial report. Check permissions, input format, installed models and helper versions without logging their output.

## Read the report

`runs` covers 1, 2, 4 and 8 CPU threads in order (Silero stays single-threaded). Each phase reports `n` and nearest-rank p50/p95 across clips. Small samples give coarse percentiles; with fewer than 20 clips p95 is the maximum.

- `stt_cold` starts a fresh process for each clip. `stt_cache_repeat` immediately repeats the same PCM in **another** new process. Both reload the model. The OS may cache weights even before the first run; the tool neither drops nor guarantees a warm page cache. Neither phase measures reuse of an ASR session.
- `tts_cold` starts a fresh process and sends one JSON line. After draining the reply, `tts_warm` sends the identical request to the same process. Each reply is a four-byte little-endian byte count followed by 44,100 Hz mono s16le PCM. `ttfa_ms` ends when the first 1,024 PCM bytes (or the entire shorter frame) reach the reader, **not** at the length header or speaker. `wall_ms` ends at the last PCM byte. Cold times include startup; warm times start at the second write.
- STT `wall_ms` covers launch through exit, including input transfer and VAD. `stt_ms` is the listener's own verification, load and decode time, zero when no speech triggered recognition. `audio_ms` uses the reported input `samples` (including silence up to the endpoint) or actual TTS frame length. `rtf` is computed per turn as wall time divided by audio duration; below 1 means faster than real time. Files are fed as fast as possible, so this is not end-of-speech latency.
- `cpu_ms` sums child user and system CPU time across threads. STT uses the difference in reaped child usage; TTS uses `/proc/PID/stat` ticks at each frame boundary, so short requests may round to zero. `peak_kib` gives sampled maxima of `VmRSS`, `VmSwap` and `smaps_rollup` PSS, nominally every 25 ms. `tts_pair` spans both requests. Short peaks can be missed. `null` means a measurement was unavailable for at least one process; the listener's dump protection can deny PSS. Do not disable it. These are individual process peaks, not simultaneous desktop memory use.
- STT `quality` is separate for each observed language. Normalize to NFC, case-fold and split into Unicode word runs (including underscores). `wer` is the sum of word edit distances divided by the total reference word count, including deletions for empty results. `term_accuracy` is hits divided by annotated terms, once per term per clip, matching whole token sequences; `null` means no annotations. Both are ratios. `empty` counts hypotheses without words; `early_endpoint` counts clips not fully consumed. A skipped tail can be silence, so neither count proves clipping.

## CI self-check

`bash tests/fixtures/r13_bench.sh` exercises the CLI with temporary synthetic protocol peers and generated bytes. It checks scoring, percentiles, duration units, process reuse, memory sampling, rejection of malformed frames and private-data redaction. It needs no weights or network. It does not measure model quality, subjective pronunciation, hardware latency or the desktop RAM budget.
