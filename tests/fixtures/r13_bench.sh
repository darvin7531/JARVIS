#!/usr/bin/env bash
# Disposable protocol peers only. No weights, audio devices or performance claims.
set -euo pipefail
umask 077
python3 -IB - <<'PY'
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

script = Path('scripts/voice_bench.py').resolve()
assert script.is_file(), 'missing R13 benchmark CLI'
bench = runpy.run_path(str(script))
assert bench['percentiles'](range(20, 0, -1)) == {'p50': 10, 'p95': 19}
assert bench['distance']('a b c d'.split(), 'a x c e f'.split()) == 3
assert bench['distance'](['a', 'b'], []) == 2
assert bench['peaks']([{'rss': 4, 'pss': 2}, {'rss': 3, 'pss': None}]) == {
    'rss': 4, 'pss': None, 'swap': None}

with tempfile.TemporaryDirectory(dir=os.getenv('RUNNER_TEMP')) as tmp:
    root = Path(tmp).resolve() / 'private-root'
    (root / 'bin').mkdir(parents=True)
    (root / 'models').mkdir()
    corpus = root / 'private-corpus.jsonl'
    for i, lang in enumerate(('ru', 'en', 'mixed', 'ru'), 1):
        name = f'private-{i}.pcm'
        (root / name).write_bytes(bytes([i, 0]) * 16000)
        with corpus.open('a') as f:
            row = dict(pcm=name, lang=lang, text='СЕКРЕТ, Key Test!', terms=['секрет', 'Key Test'])
            if i == 4:
                row.update(text='Секрет', terms=[])
            f.write(json.dumps(row) + '\n')

    def peer(name, body):
        path = root / 'bin' / ('jarvis-' + name)
        path.write_text('''#!/usr/bin/python3
import json, sys, struct, time
from pathlib import Path
time.sleep(0.06)  # Make the synthetic worker visible to /proc sampling.
assert Path(sys.argv[1]) == Path(sys.argv[0]).parents[1] / 'models'
assert sys.argv[2] in ('1', '2', '4', '8')
print('private-diagnostic', file=sys.stderr)
''' + body)
        path.chmod(0o700)

    peer('listen', '''
assert len(sys.argv) == 3
pcm = sys.stdin.buffer.read()
assert pcm == bytes([pcm[0], 0]) * 16000
text = ['секрет KEY test', 'секрет keyboard test', '', 'ошибка'][pcm[0]-1]
print(json.dumps(dict(text=text, samples=8000, stt_ms=125)))
''')
    peer('speak', '''
assert sys.argv[3:] == ['F2']
for i in range(2):
    phrase = json.loads(sys.stdin.buffer.readline())
    assert phrase['lang'] in ('ru', 'en') and phrase['text'] in ('СЕКРЕТ, Key Test!', 'Секрет')
    if i == 0: first = phrase
    assert first == phrase
    size = 88200 * (i + 1)
    sys.stdout.buffer.write(struct.pack('<I', size) + bytes(size))
    sys.stdout.buffer.flush()
assert sys.stdin.buffer.read() == b''
''')

    def run(ok, *stt):
        result = subprocess.run([sys.executable, '-I', script, root, corpus, 'F2', *stt],
                                capture_output=True, timeout=30)
        assert b'private' not in result.stderr + result.stdout
        if not ok:
            assert result.returncode != 0 and not result.stdout
            assert result.stderr == b'voice_bench: measurement failed\n'
            return
        assert result.returncode == 0 and not result.stderr
        data = json.loads(result.stdout)
        report = json.dumps(data, ensure_ascii=False).casefold()
        assert not any(word in report for word in ('секрет', 'keyboard', 'key test', 'ошибка'))
        return data

    data = run(True)
    assert data['style'] == 'F2'
    assert [r['threads'] for r in data['runs']] == [1, 2, 4, 8]
    for run_data in data['runs']:
        for phase in ('stt_cold', 'stt_cache_repeat'):
            s = run_data[phase]
            assert s['n'] == 4 and s['stt_ms']['p50'] == 125
            assert s['quality']['ru']['wer'] == 0.25 and s['quality']['mixed']['wer'] == 1
            assert s['quality']['mixed']['empty'] == 1 and s['quality']['ru']['early_endpoint'] == 2
            assert abs(s['quality']['en']['wer'] - 1/3) < 1e-6
            assert s['quality']['en']['term_accuracy'] == 0.5
            assert s['quality']['mixed']['term_accuracy'] == 0
            assert abs(s['rtf']['p95'] - s['wall_ms']['p95'] / 500) < 1e-6
        for phase, ms in [('tts_cold', 1000), ('tts_warm', 2000)]:
            t = run_data[phase]
            assert t['n'] == 4 and 0 < t['ttfa_ms']['p50'] <= t['wall_ms']['p50']
            assert abs(t['rtf']['p50'] - t['wall_ms']['p50'] / ms) < 1e-6
        for phase in ('stt_cold', 'stt_cache_repeat', 'tts_cold', 'tts_warm'):
            assert run_data[phase]['cpu_ms']['p50'] >= 0
        for phase in ('stt_cold', 'stt_cache_repeat', 'tts_pair'):
            peak = run_data[phase]['peak_kib']
            assert peak['rss'] > 0 and peak['pss'] > 0 and peak['swap'] >= 0

    default = root / 'bin/jarvis-listen'
    alternate = default.rename(root / 'bin/jarvis-listen-local-2')
    run(True, 'local-2')
    alternate.rename(default)
    run(False, 'local-2')
    run(False, '../listen')
    saved = corpus.read_bytes()
    corpus.write_text('{"private":"invalid"}')
    run(False)
    corpus.write_bytes(saved)
    corpus.chmod(0o644)
    run(False)
    corpus.chmod(0o600)
    pcm = root / 'private-1.pcm'
    pcm.rename(root / 'other.pcm')
    pcm.symlink_to('other.pcm')
    run(False)
    pcm.unlink()
    (root / 'other.pcm').rename(pcm)
    speaker = root / 'bin/jarvis-speak'
    original = speaker.read_bytes()
    peer('speak', '''
for line in sys.stdin.buffer:
    sys.stdout.buffer.write(struct.pack('<I', 3) + b'abc')
    sys.stdout.buffer.flush()
''')
    run(False)
    for payload in (b'\x04\0\0\0aa', b'\0\0'):
        peer('speak', f'sys.stdin.buffer.readline(); sys.stdout.buffer.write({payload!r})')
        run(False)
    speaker.write_bytes(original)
    peer('listen', "sys.stdin.buffer.read(); print('{\"text\":\"private\",\"samples\":true,\"stt_ms\":1}')")
    run(False)
print('R13 benchmark: synthetic math, process protocol and redaction checks passed')
PY
