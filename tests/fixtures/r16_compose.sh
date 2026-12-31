#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
rev=$(git rev-parse HEAD)
cd "dist/$rev"
export JARVIS_IMAGE="jarvis-web:$rev" COMPOSE_PROJECT_NAME="ci-r16-$GITHUB_RUN_ID"
compose() { docker compose --env-file /dev/null -f compose.yaml --profile ollama "$@"; }
trap 'compose down -v' EXIT
trap 'compose ps; compose logs --tail 20 core panel' ERR
bash start.sh init
bash start.sh status
[[ -z $(compose ps -aq ollama) ]]
[[ $(docker inspect -f '{{.HostConfig.NetworkMode}}' "$(compose ps -q core)") == none ]]
[[ $(compose port panel 8787) == 127.0.0.1:8787 ]]
compose exec -T panel jarvis doctor /data/private/core
compose exec -T panel jarvis client --socket /data/private/core/daemon.sock ping
compose exec -T panel sh -ec 'test ! -e /data/private/core/models && test -x /data/private/core/bin/jarvis-listen && test -x /data/private/core/bin/jarvis-speak'
python3 -I - <<'PY'
import http.cookiejar, json, secrets, subprocess, urllib.request
client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
origin = 'http://127.0.0.1:8787'
def post(op, **data):
    req = urllib.request.Request(origin+'/api',json.dumps(dict(op=op,data=data)).encode(),
        {'Content-Type':'application/json','Origin':origin,'X-Panel':'1'})
    with client.open(req, timeout=600) as response:
        if op == 'chat':
            *deltas, final = [json.loads(line) for line in response]
            return ''.join(frame['delta'] for frame in deltas), final['ok']
        return json.load(response)['ok']
invite = subprocess.check_output(['bash','start.sh','invite'],text=True).strip()
password = secrets.token_urlsafe(24)
assert post('setup',invite=invite,password=password)['active']
assert post('metrics')['daemon']
default = post('provider')
assert default['kind']=='openai' and not default['configured'] and not default['blocked']
assert post('voice.status')['speaker']
assert post('speech.status')['available']
assert post('ctl.summary')['tasks']==[]
print('Packaged panel: owner, live daemon IPC, policy, voice helpers and empty queue OK', flush=True)
assert post('speech.install', accept='parakeet-silero-supertonic3')
assert 'M1' in post('voice.status')['styles']
text='Сегодня утром на улице хорошая погода'
raw=bytes.fromhex(post('voice.speak',style='M1',text=text)['pcm'])
assert len(raw)>44100
import array
samples=array.array('h',raw)
pcm=array.array('h',(samples[i*441//160] for i in range(len(samples)*160//441))).tobytes()
heard=post('voice.transcribe',stt='',pcm=pcm.hex())['text'].lower()
assert any(word in heard for word in ('сегодня','утром','улиц','хорош','погод'))
print('Packaged speech: verified download, Supertonic 3 to Parakeet RU OK', flush=True)

def start(command):
    subprocess.run(['bash','start.sh',command], check=True)

def chat(word):
    reply, result = post('chat', tier='t2', destination=dest, text=f'Reply only with the word {word}.',
                         session=dict(id=None, revision=0, context=False), **{'class':'public'})
    assert word in reply and result['tokens'] > 0
    return result

start('ollama')
assert post('provider') == default
dest = dict(kind='local', base_url='http://127.0.0.1:11434/v1', model='jarvis-tools:latest')
settings = post('save_provider', kind='local', base_url=dest['base_url'], max_output=64,
                models=dict.fromkeys(('t1','t2','t3'), dest['model']), limit=100000, allow_public=True)
assert not settings['has_key'] and settings['limit_locked'] is False
first = chat('Marigold')
assert post('provider') == dict(settings, limit_locked=True)
start('stop')
assert not subprocess.check_output(['docker','compose','--env-file','/dev/null','-f','compose.yaml',
                                    '--profile','ollama','ps','-q','ollama']).strip()
start('up')
with client.open(origin+'/session', timeout=10) as response:
    session = json.load(response)
    assert not session['active'] and not session['setup']
assert post('login',password=password)['active']
assert post('provider') == dict(settings, limit_locked=True)
turn, = post('session.open',id=first['session']['id'])['turns']
assert 'Marigold' in turn['reply'] and turn['model']==dest['model']
second = chat('Redwood')
assert post('ctl.summary')['usage']['inference']['used'] == first['tokens'] + second['tokens']
print('Packaged Qwen: two metered owner chats, provider and history survived restart')
PY
docker inspect "$(compose ps -q ollama)" | jq -e --arg panel "$(compose ps -q panel)" '
  .[0] | .HostConfig.NetworkMode == ("container:" + $panel) and
  (.HostConfig.PortBindings | length == 0) and (.Config.Env | index("OLLAMA_NO_CLOUD=1") != null) and
  ([.Mounts[] | select(.Type != "tmpfs") | .Destination] == ["/root/.ollama"])'
compose exec -T panel python3 -I - <<'PY'
import socket
with socket.create_connection(('127.0.0.1', 11434), timeout=2):
    pass
with socket.socket() as sock:
    sock.settimeout(2)
    assert sock.connect_ex((socket.gethostbyname(socket.gethostname()), 11434)) != 0
PY
compose exec -T ollama ollama rm jarvis-tools:latest
if bash start.sh up; then exit 1; fi
bash start.sh ollama
compose exec -T ollama touch /root/.ollama/fixture
bash start.sh ollama-off
bash start.sh up
[[ -z $(compose ps -aq ollama) ]]
compose exec -T panel jarvis client --socket /data/private/core/daemon.sock ping
bash start.sh ollama
compose exec -T ollama test -e /root/.ollama/fixture
compose exec -T ollama ollama show jarvis-tools:latest >/dev/null
