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
compose() { docker compose --env-file /dev/null -p "${COMPOSE_PROJECT_NAME:-jarvis-web}" -f compose.yaml "$@"; }
case ${1:-} in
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
        compose up -d --wait --wait-timeout 60
        printf 'Open %s via your secure connection. Run bash start.sh invite privately.\n' "$JARVIS_ORIGIN"
    fi ;;
  invite) compose exec -T panel cat /data/private/invite ;;
  up) compose up -d --wait --wait-timeout 60 ;;
  stop) compose stop ;;
  pause) compose stop core ;;
  status) compose ps ;;
  *) printf 'Usage: bash start.sh init|invite|status|stop|up|pause|build\n' >&2; exit 2 ;;
esac
