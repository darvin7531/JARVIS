#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
rev=$(git rev-parse HEAD)
cd "dist/$rev"
export JARVIS_IMAGE="jarvis-web:$rev" COMPOSE_PROJECT_NAME="ci-r16-$GITHUB_RUN_ID"
compose() { docker compose --env-file /dev/null -f compose.yaml "$@"; }
trap 'compose down -v' EXIT
trap 'compose ps; compose logs --tail 20 core panel' ERR
bash start.sh init
bash start.sh status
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
        return json.load(response)['ok']
invite = subprocess.check_output(['bash','start.sh','invite'],text=True).strip()
assert post('setup',invite=invite,password=secrets.token_urlsafe(24))['active']
assert post('metrics')['daemon']
assert post('provider')['blocked'] is False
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
print('Packaged speech: verified download, Supertonic 3 to Parakeet RU OK')
PY
bash start.sh stop
bash start.sh up
curl -fsS http://127.0.0.1:8787/session | jq -e '(.active == false) and (.setup == false)'
