#!/usr/bin/env bash
# Disposable GitHub-hosted Ubuntu x64 runner only. Keep the installation for later steps in this job.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && ${RUNNER_ARCH:-} == X64 ]]
umask 077
root=$(mktemp -d "${RUNNER_TEMP:?}/listen.XXXXXXXX")
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends build-essential cmake ninja-build curl \
    libssl-dev nlohmann-json3-dev python3 espeak-ng sox
bash native/listen/build.sh "$root"

mkdir "$root/models"
cd "$root/models"
fetch() { curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 300 "$1" -o "$2"; }
hf=https://huggingface.co/handy-computer/parakeet-ultra-gguf
rev=a1539be1b849ea7463b88343e5277b373d0c4ea9
gguf=parakeet-ultra-Q4_K_M.gguf
fetch "$hf/raw/$rev/$gguf" pointer
oid=$(awk -F: '/^oid sha256:/ {print $2}' pointer)
[[ $oid == c69b7a5f9071a7afd8a1818ef7ae542c386c4b01ed0cac380c19a99947646bf9 ]]
grep -Fxq 'size 486280096' pointer
fetch "$hf/resolve/$rev/$gguf" "$gguf"
printf '%s  %s\n' "$oid" "$gguf" | sha256sum --check --status
printf 'Parakeet Ultra Q4_K_M: verified revision %s LFS oid sha256:%s\n' "$rev" "$oid"
silero=https://raw.githubusercontent.com/snakers4/silero-vad/5cd7945676eb32225748052e2e6a0580e4686a08
fetch "$silero/src/silero_vad/data/silero_vad.onnx" silero_vad.onnx
printf '%s  silero_vad.onnx\n' 1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3 | sha256sum --check --status
cd "$root"
python3 -I - <<'PY'
import json
import os
import subprocess as sp


def speak(voice, phrase):
    wav = sp.check_output(['espeak-ng', '-v', voice, '-s', '145', '-z', '--stdout', phrase])
    pcm = sp.run(['sox', '-D', '-t', 'wav', '-', '-t', 'raw', '-b', '16', '-e', 'signed-integer',
                  '-L', '-c', '1', '-r', '16000', '-'], input=wav, stdout=sp.PIPE, check=True).stdout
    return pcm if len(pcm) % 1024 else pcm + bytes(2)


def listen(pcm, *args, threads='2', hold=False, count=1, reject=False, models='models'):
    cmd = ['bin/jarvis-listen', models, threads, *args]
    with sp.Popen(cmd, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE) as p:
        writer = os.dup(p.stdin.fileno()) if hold else None
        try:
            out, err = p.communicate(pcm, timeout=60)
        except sp.TimeoutExpired:
            p.kill()
            raise AssertionError('no endpoint while input open' if hold else 'STT timeout') from None
        finally:
            if hold:
                os.close(writer)
        assert not err
        if reject:
            assert p.returncode > 0 and not out
            return
        assert p.returncode == 0, p.returncode
    assert out.endswith(b'\n') and out.count(b'\n') == count
    rows = [json.loads(line) for line in out.splitlines()]
    for row in rows:
        assert row.keys() == {'text', 'samples', 'stt_ms'} and type(row['text']) is str
        assert type(row['samples']) is int and 0 <= row['samples'] <= len(pcm) // 2
        assert type(row['stt_ms']) is int and row['stt_ms'] >= 0
    return rows


listen(b'', threads='3', reject=True)
listen(b'', '0', '256', '640', reject=True)
listen(b'', '50', '2001', '640', reject=True)
listen(b'', '50', '256', '0', reject=True)
listen(b'\x00', reject=True)
assert listen(bytes(960000), hold=True) == [{'text': '', 'samples': 480000, 'stt_ms': 0}]
assert listen(bytes(1026)) == [{'text': '', 'samples': 513, 'stt_ms': 0}]

en = speak('en-us', 'Please open the window and turn on the light')
ru = speak('ru', 'Сегодня утром на улице хорошая погода')
os.mkdir('invalid')
os.link('models/silero_vad.onnx', 'invalid/silero_vad.onnx')
with open('invalid/parakeet-ultra-Q4_K_M.gguf', 'wb') as f:
    f.truncate(486280096)
listen(en, models='invalid', reject=True)
os.mkdir('dumps')
os.environ['TRANSCRIBE_DUMP_DIR'] = os.path.abspath('dumps')
for threads in ('1', '2', '4', '8'):
    rows = listen(en, '--repeat', '2', threads=threads, count=2)
    for row in rows:
        assert row['samples'] == len(en) // 2 and row['stt_ms'] > 0
        assert any(word in row['text'].lower() for word in ('window', 'light', 'open'))
    print('EN PTT: threads', threads, 'samples', rows[0]['samples'], 'first/warm ms', *(r['stt_ms'] for r in rows))

stream = bytes(32000) + ru + bytes(64000)
normal, = listen(stream, hold=True)
short, = listen(stream, '50', '320', '384', hold=True)
for row in (normal, short):
    assert (32000 + len(ru)) // 2 <= row['samples'] < len(stream) // 2
    assert any(word in row['text'].lower() for word in ('сегодня', 'утром', 'улиц', 'хорош', 'погод'))
assert normal['samples'] - short['samples'] == (640 - 384) * 16
assert not os.listdir('dumps')
print('RU endpoint before EOF: samples', normal['samples'], short['samples'])
PY
printf 'R13_LISTEN_ROOT=%s\n' "$root" >> "${GITHUB_ENV:?}"
