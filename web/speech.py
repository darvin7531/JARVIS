"""One opt-in, no-overwrite installation of the pinned desktop speech assets."""
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path


GGUF = 'parakeet-ultra-Q4_K_M.gguf'
ASR = 'https://huggingface.co/handy-computer/parakeet-ultra-gguf/resolve/a1539be1b849ea7463b88343e5277b373d0c4ea9/'
VAD = 'https://raw.githubusercontent.com/snakers4/silero-vad/5cd7945676eb32225748052e2e6a0580e4686a08/'
REPO = 'supertone-oss-archive/supertonic-3'
REV = 'aafc6e32416a594460b32413efc49d7fe4ce6d46'


def fetch(url, path, size=None, digest=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(['/usr/bin/curl', '--disable', '--proto', '=https', '--proto-redir', '=https',
                    '--fail', '--location', '--silent', '--retry', '2', '--connect-timeout', '10',
                    '--max-time', '300', '--max-filesize', str(size or 1048576), '-o', path, url],
                   env={}, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if size and path.stat().st_size != size:
        raise ValueError('invalid length')
    if digest:
        with path.open('rb') as f:
            if hashlib.file_digest(f, 'sha256').hexdigest() != digest:
                raise ValueError('invalid digest')


def install(root):
    dest = root / 'models'
    if os.path.lexists(dest) or os.path.lexists(root / 'local-only'):
        raise ValueError('models exist or downloads disabled')
    if shutil.disk_usage(root).free < 2 * 1024**3:
        raise ValueError('disk space')
    with tempfile.TemporaryDirectory(dir=root, prefix='.speech-') as tmp:
        stage = Path(tmp) / 'models'
        fetch(ASR + GGUF, stage / GGUF, 486280096,
              'c69b7a5f9071a7afd8a1818ef7ae542c386c4b01ed0cac380c19a99947646bf9')
        fetch(ASR + 'NOTICE', stage / 'Parakeet-NOTICE')
        fetch(VAD + 'src/silero_vad/data/silero_vad.onnx', stage / 'silero_vad.onnx', 2327524,
              '1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3')
        fetch(VAD + 'LICENSE', stage / 'Silero-LICENSE')
        info = Path(tmp) / 'metadata'
        fetch(f'https://huggingface.co/api/models/{REPO}/revision/{REV}?blobs=true', info)
        meta = json.loads(info.read_bytes())
        if meta['sha'] != REV:
            raise ValueError('wrong revision')
        files = {f['rfilename']: f for f in meta['siblings']}
        names = ['LICENSE', 'onnx/tts.json', 'onnx/unicode_indexer.json']
        names.extend(f'onnx/{n}.onnx' for n in ('duration_predictor','text_encoder','vector_estimator','vocoder'))
        names.extend(f'voice_styles/{s}{n}.json' for s in 'MF' for n in range(1, 6))
        if sum(files[n]['size'] for n in names) > 1024**3:
            raise ValueError('unexpected model size')
        for name in names:
            item = files[name]
            digest = item.get('lfs', {}).get('sha256')
            if name.endswith('.onnx') and not digest:
                raise ValueError('missing digest')
            fetch(f'https://huggingface.co/{REPO}/resolve/{REV}/{name}', stage / name, item['size'], digest)
        if 'OpenRAIL-M' not in ''.join((stage / 'LICENSE').read_text().split()):
            raise ValueError('missing terms')
        if json.loads((stage / 'onnx/tts.json').read_bytes())['ae']['sample_rate'] != 44100:
            raise ValueError('bad sample rate')
        if os.path.lexists(root / 'local-only') or os.path.lexists(dest):
            raise ValueError('state changed')
        subprocess.run(['/usr/bin/mv', '-Tn', stage, dest], check=True, env={})
        if stage.exists():
            raise ValueError('destination changed')
