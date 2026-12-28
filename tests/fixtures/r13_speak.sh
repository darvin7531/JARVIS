#!/usr/bin/env bash
# Disposable GitHub-hosted Ubuntu runner only. Keep the installation for later steps of this job.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
[[ ${RUNNER_OS:-} == Linux && ${RUNNER_ARCH:-} == X64 ]]
umask 077
root=$(mktemp -d "${RUNNER_TEMP:?}/r13-speak.XXXXXXXX")
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends ca-certificates curl g++ nlohmann-json3-dev python3
TMPDIR=$root bash native/speak/build.sh "$root"

repo=supertone-oss-archive/supertonic-3
rev=aafc6e32416a594460b32413efc49d7fe4ce6d46
fetch() { curl --proto '=https' -fsSL --retry 3 --max-time 300 -o "$2" "$1"; }
mkdir -p "$root/models/onnx" "$root/models/voice_styles"
fetch "https://huggingface.co/api/models/$repo/revision/$rev?blobs=true" "$root/meta.json"
for path in LICENSE onnx/{tts,unicode_indexer}.json onnx/{duration_predictor,text_encoder,vector_estimator,vocoder}.onnx voice_styles/{M,F}{1..5}.json; do
    fetch "https://huggingface.co/$repo/resolve/$rev/$path" "$root/models/$path"
done

timeout 180s python3 - "$root" "$rev" <<'PY'
import array
import hashlib
import json
from pathlib import Path
import struct
import subprocess as sp
import sys

root = Path(sys.argv[1])
models = root / 'models'
meta = json.loads((root / 'meta.json').read_bytes())
assert meta['sha'] == sys.argv[2]
files = {item['rfilename']: item for item in meta['siblings']}
for path in models.rglob('*'):
    if path.is_file():
        item = files[path.relative_to(models).as_posix()]
        assert path.stat().st_size == item['size']
        if path.suffix == '.onnx':
            with path.open('rb') as f:
                assert hashlib.file_digest(f, 'sha256').hexdigest() == item['lfs']['sha256']
assert 'OpenRAIL-M' in ''.join((models / 'LICENSE').read_text().split())
assert json.loads((models / 'onnx/tts.json').read_bytes())['ae']['sample_rate'] == 44100

cmd = [root / 'bin/jarvis-speak', models, '2', 'M1']
def request(lang, text):
    return json.dumps(dict(lang=lang, text=text), ensure_ascii=False).encode() + b'\n'

# Read each reply before the next write: buffering until EOF would deadlock.
with sp.Popen(cmd + ['4'], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as p:
    for lang, text in [('ru', 'Это синтезированная речь.'), ('en', 'This voice is synthetic.'),
                       ('na', 'Это тест Supertonic.')]:
        p.stdin.write(request(lang, text))
        p.stdin.flush()
        header = p.stdout.read(4)
        assert len(header) == 4, (lang, p.wait())
        size, = struct.unpack('<I', header)
        assert 0 < size <= 30 * 44100 * 2 and size % 2 == 0
        pcm = p.stdout.read(size)
        assert len(pcm) == size and not pcm.startswith(b'RIFF')
        samples = array.array('h', pcm)
        assert min(samples) < -100 and max(samples) > 100 and len(set(samples)) > 256
        print(f'{lang}: PCM frame OK', flush=True)
    p.stdin.close()
    assert not p.stdout.read() and not p.stderr.read() and p.wait() == 0

boundary = request('ru', 'Это синтезированная речь.'.ljust(240))
result = sp.run(cmd[:3] + ['F5'], input=boundary.rjust(4097), capture_output=True, timeout=30)
assert result.returncode == 0 and not result.stderr
assert struct.unpack('<I', result.stdout[:4])[0] == len(result.stdout) - 4 > 0

for args, line in [(cmd[:2] + ['3', 'M1'], b''), (cmd[:3] + ['../M1'], b''),
                   (cmd + ['0'], b''), (cmd + ['33'], b''),
                   (cmd, request('de', 'private')), (cmd, request('ru', 'я' * 241)),
                   (cmd, b' ' * 4096 + request('en', 'private')), (cmd, b'{invalid}\n')]:
    result = sp.run(args, input=line, capture_output=True, timeout=30)
    assert result.returncode == 2 and not result.stdout and not result.stderr
PY
printf 'R13_SPEAK_ROOT=%s\n' "$root" >> "${GITHUB_ENV:?}"
