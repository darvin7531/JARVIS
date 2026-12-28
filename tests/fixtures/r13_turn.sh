#!/usr/bin/env bash
# Real VAD, ASR and TTS, with a deterministic loopback text provider and no physical devices.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
umask 077
root=$(mktemp -d "${RUNNER_TEMP:?}/r13-turn.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
core=$root/core
target/debug/jarvis workspace create --workspace "$core" --tool-limit 0
for base in "${R13_LISTEN_ROOT:?}" "${R13_SPEAK_ROOT:?}"; do
    cp -a "$base/bin" "$base/lib" "$base/models" "$core/"
done
timeout 160s python3 -I - "$core" <<'PY'
import array, json, socket, subprocess as sp, sys
from pathlib import Path
root = Path(sys.argv[1])
(root / 'voice.json').write_text(json.dumps(dict(threads=2, style='M1', microphone=False)))
with socket.socket() as sock:
    sock.bind(('127.0.0.1', 0))
    sock.settimeout(45)
    sock.listen()
    model = dict(name='local', tier='t1', trusted_local=True, trusted_no_truncation=True,
                 port=sock.getsockname()[1], capabilities=['text'], allowed_data=['sensitive'])
    budget = dict(workspace=str(root), limit_tokens=12000, max_input_tokens=2048)
    (root / 'models.json').write_text(json.dumps(dict(models=[model], budget=budget)))
    english = ('en-us', 'Please open the window and turn on the light', ('window','light','open'))
    russian = ('ru', 'Сегодня утром на улице хорошая погода', ('сегодня','утром','улиц','хорош','погод'))
    for (lang, words, expected), named in [(english, False), (russian, False), (russian, True)]:
        if named:
            # Keep the native runtime in place; only the named listener exists for this turn.
            (root / 'bin/jarvis-listen').rename(root / 'bin/jarvis-listen-cpu')
            (root / 'voice.json').write_text(json.dumps(dict(threads=2, style='M1', microphone=False, stt='cpu')))
        wav = sp.check_output(['espeak-ng','-v',lang,'-s','145','-z','--stdout',words])
        pcm = sp.run(['sox','-D','-t','wav','-','-t','raw','-b','16','-e','signed-integer',
                      '-L','-c','1','-r','16000','-'],input=wav,stdout=sp.PIPE,check=True).stdout
        with sp.Popen(['target/debug/jarvis','voice','pipe',root],stdin=sp.PIPE,stdout=sp.PIPE,stderr=sp.PIPE) as turn:
            turn.stdin.write(pcm)
            turn.stdin.close()
            turn.stdin = None
            while True:
                sock.settimeout(0.5)
                try:
                    conn, _ = sock.accept()
                    break
                except TimeoutError:
                    assert turn.poll() is None, turn.stderr.read()[:512]
            with conn, conn.makefile('rb') as request:
                conn.settimeout(5)
                assert request.readline().startswith(b'POST ')
                headers = {}
                while True:
                    line = request.readline(8192)
                    assert line
                    if line == b'\r\n':
                        break
                    name, value = line.lower().split(b':',1)
                    headers[name] = value
                body = json.loads(request.read(int(headers[b'content-length'])))
                assert any(key in body['prompt'].lower() for key in expected)
                conn.sendall(b'HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n')
                for row in [dict(response='Это синтезированная речь. ',done=False),
                            dict(response='Docker is ready!',done=True,done_reason='stop',prompt_eval_count=32,eval_count=16)]:
                    conn.sendall(json.dumps(row).encode()+b'\n')
            audio, log = turn.communicate(timeout=60)
            assert turn.returncode == 0 and b'Docker' not in log, log[:512]
            report = json.loads(log.splitlines()[-1])
            assert report['voice']=='complete' and report['output_samples']==len(audio)//2
            samples = array.array('h', audio)
            assert len(samples)>22050 and min(samples)<-100 and max(samples)>100
            print(lang, 'named' if named else 'default', 'voice turn OK:', len(samples), 'output samples', flush=True)
PY
