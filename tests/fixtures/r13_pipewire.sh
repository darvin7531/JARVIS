#!/usr/bin/env bash
# Runs inside the screen fixture's private Wayland session and a private D-Bus.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
[[ ${WLR_BACKENDS:-} == headless && $XDG_RUNTIME_DIR == "$RUNNER_TEMP"/r13.* ]]
export HOME=$XDG_RUNTIME_DIR/home
mkdir -m 700 "$HOME"
pipewire >"$HOME/pw.log" 2>&1 & pw=$!
wireplumber >"$HOME/wp.log" 2>&1 & wp=$!
mako >"$HOME/mako.log" 2>&1 & notices=$!
trap 'kill "$notices" "$wp" "$pw" 2>/dev/null || :; wait || :' EXIT
timeout 10 bash -c 'until pw-cli info 0 >/dev/null 2>&1 && makoctl list >/dev/null 2>&1; do sleep .1; done'
pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=R13_Sink media.class=Audio/Sink object.linger=true audio.position=[ FL FR ] }'
pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=R13_Source media.class=Audio/Source/Virtual object.linger=true audio.position=[ MONO ] adapter.auto-port-config={ mode=dsp monitor=true position=preserve } }'
timeout 10 bash -c 'until wpctl inspect @DEFAULT_AUDIO_SOURCE@ | grep -q R13_Source && wpctl inspect @DEFAULT_AUDIO_SINK@ | grep -q R13_Sink; do sleep .1; done'
core=$HOME/voice
target/debug/jarvis workspace create --workspace "$core" --tool-limit 0
timeout 30 python3 -I - "$core" <<'PY'
import json, subprocess as sp, sys, time
from pathlib import Path
root = Path(sys.argv[1])
(root/'bin').mkdir()
(root/'voice.json').write_text(json.dumps(dict(microphone=True,style='M1',threads=1)))
model = dict(name='local', tier='t1', trusted_local=True, trusted_no_truncation=True,
             port=1, capabilities=['text'], allowed_data=['sensitive'])
budget = dict(workspace=str(root),limit_tokens=10000,max_input_tokens=2048)
(root/'models.json').write_text(json.dumps(dict(models=[model],budget=budget)))
for engine, body in [('listen', '''
raw = sys.stdin.buffer.read()
assert len(raw)>=4096 and not any(raw)
print(json.dumps(dict(text='ping', samples=len(raw)//2, stt_ms=1)))
'''),('speak', '''
assert json.loads(sys.stdin.readline())['text']=='pong'
frame = bytes(44100)
sys.stdout.buffer.write(len(frame).to_bytes(4, 'little')+frame)
''')]:
    path=root/'bin'/('jarvis-'+engine)
    path.write_text('#!/usr/bin/python3\nimport sys,json\n'+body)
    path.chmod(0o700)
jarvis='target/debug/jarvis'
with sp.Popen([jarvis,'voice','hold',root],stdout=sp.PIPE,stderr=sp.PIPE) as p:
    info=json.loads(p.stderr.readline())
    assert info['voice']=='microphone', info
    for _ in range(50):
        if 'Микрофон включён' in sp.check_output(['makoctl','list'],text=True):
            break
        assert p.poll() is None, p.stderr.read()
        time.sleep(.05)
    else:
        raise AssertionError('no microphone notice')
    time.sleep(1)
    assert p.poll() is None, p.stderr.read()
    sp.run([jarvis,'voice','release',root,info['turn_id']],check=True,stdout=sp.DEVNULL)
    out,log=p.communicate(timeout=10)
    assert not out and p.returncode==0, log
    assert json.loads(log.splitlines()[-1])['output_samples']==22050
    print('PipeWire: virtual capture, microphone notification, release and playback OK')
PY
