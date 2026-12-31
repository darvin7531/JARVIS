#!/usr/bin/env bash
# Launch one specific revision. Never replace a live installation on first setup.
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")"
rev=${PWD##*/}
[[ $rev =~ ^[0-9a-f]{40}$ ]] || { printf 'Keep the dist/<commit>/ directory name.\n' >&2; exit 1; }
export JARVIS_IMAGE="jarvis-web:$rev"
export JARVIS_ORIGIN=${JARVIS_ORIGIN:-http://127.0.0.1:8787}
export JARVIS_HOST=${JARVIS_ORIGIN#*://}
unset COMPOSE_PROFILES
compose() { docker compose --env-file /dev/null -p "${COMPOSE_PROJECT_NAME:-jarvis-web}" -f compose.yaml "$@"; }
all() { compose --profile ollama --profile browser "$@"; }
start_browser() {
    local image="$JARVIS_IMAGE-browser"
    docker image inspect "$image" >/dev/null 2>&1 || compose --profile browser build browser
    up browser
}
up() { compose up -d --wait --wait-timeout 60 "$@"; }
model=qwen3:4b-instruct-2507-q4_K_M
digest=0edcdef34593eac1aa2be9c7d06c432dcf81945adca5eca2f27662c18f168ba0
has_model() {
    compose exec -T panel python3 -I -c '
import http.client, json, sys
conn = http.client.HTTPConnection("127.0.0.1", 11434, timeout=10)
conn.request("GET", "/api/tags")
response = conn.getresponse()
models = json.load(response)["models"] if response.status == 200 else []
sys.exit(not any(m["name"] == sys.argv[1] and m["digest"] == sys.argv[2] for m in models))
' "$model" "$digest"
}
disable() { all rm --stop --force ollama; }
case ${1:-} in
  ollama)
    [[ -n $(compose ps -q panel) ]] || { printf 'Start the panel first.\n' >&2; exit 1; }
    trap disable EXIT
    up ollama
    if ! has_model; then
        all exec -T ollama ollama pull "$model"
        has_model || { printf 'Unexpected Qwen digest.\n' >&2; exit 1; }
    fi
    all exec -T ollama sh -ec '
        printf "FROM %s\nPARAMETER temperature 0\nPARAMETER seed 42\n" "$1" > /tmp/Modelfile
        ollama create jarvis-tools:latest -f /tmp/Modelfile
    ' sh "$model"
    trap - EXIT
    printf 'Ollama ready: http://127.0.0.1:11434/v1 · jarvis-tools:latest\n' ;;
  ollama-off) disable ;;
  browser)
    [[ -n $(compose ps -q panel) ]] || { printf 'Start the panel first.\n' >&2; exit 1; }
    start_browser ;;
  browser-off)
    all rm --stop --force browser
    compose run --rm -T --no-deps --entrypoint rm browser -f /run/browser/worker.sock ;;
  init|build)
    sha256sum --strict -c SHA256SUMS
    work=$(mktemp -d .web.XXXXXXXX)
    trap 'rm -rf -- "$work"' EXIT
    tar -xf "jarvis-linux-x86_64-$rev.tar.gz" -C "$work"
    (cd "$work/jarvis-linux-x86_64-$rev" && sha256sum --strict -c SHA256SUMS)
    mkdir -p "$work/package/speech"
    cp "$work/jarvis-linux-x86_64-$rev/jarvis" "$work/package/"
    tar -xf "jarvis-speech-linux-x86_64-$rev.tar.gz" -C "$work/package/speech"
    tar -xf "jarvis-web-$rev.tar.gz" -C "$work/package"
    docker build -t "$JARVIS_IMAGE" "$work/package"
    if [[ $1 == init ]]; then
        compose run --rm -T --no-deps panel init
        up
        printf 'Open %s via your secure connection. Run bash start.sh invite privately.\n' "$JARVIS_ORIGIN"
    fi ;;
  invite) compose exec -T panel cat /data/private/invite ;;
  up)
    # A stopped sidecar retains the opt-in across releases; its volume alone does not.
    if [[ -n $(all ps -aq browser) ]]; then start_browser; fi
    sidecar=$(all ps -aq ollama)
    if [[ -n $sidecar ]]; then
        compose --profile ollama up -d --wait --wait-timeout 60
        has_model && all exec -T ollama ollama show jarvis-tools:latest >/dev/null || {
            printf 'Run bash start.sh ollama to repair or bash start.sh ollama-off to disable.\n' >&2
            exit 1
        }
    else
        up
    fi ;;
  stop) all stop ;;
  pause) compose stop core ;;
  status) all ps ;;
  *) printf 'Usage: bash start.sh init|invite|status|stop|up|pause|build|ollama|ollama-off|browser|browser-off\n' >&2; exit 2 ;;
esac
