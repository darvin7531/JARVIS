#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $EUID != 0 ]]
cd "$(dirname "$0")/../.."
rev=$(git rev-parse HEAD)
work=$(mktemp -d)
release="$work/$rev"
mkdir "$release"
cp deploy/web/{compose.yaml,start.sh} "$release/"
export COMPOSE_PROJECT_NAME="ci-browser-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT" JARVIS_IMAGE="jarvis-web:$rev"
compose() { docker compose --env-file /dev/null -f "$release/compose.yaml" --profile browser "$@"; }
trap 'compose down -v; rm -rf "$work"' EXIT
# A dedicated runtime; never grant a sandbox access to arbitrary host sockets.
curl -fsSL --retry 2 -o "$work/gvisor.tbz" https://github.com/gvisor/gvisor/releases/download/release-20261230.0/gvisor-x86_64.tar.bz2
printf '%s  %s\n' 40cd313d09ae62d9b92e389b19686d29506768c5ac1b175b2a058f992e87cd37 "$work/gvisor.tbz" | sha256sum -c -
tar -xjf "$work/gvisor.tbz" -C "$work" runsc
sudo install -m755 "$work/runsc" /usr/local/bin/runsc
sudo /usr/local/bin/runsc install --runtime=jarvis-runsc -- --host-uds=create
sudo systemctl restart docker
# Only the Python gateway is needed here; r16_compose exercises the full build.
docker build -q -f deploy/web/Dockerfile --target gateway -t "$JARVIS_IMAGE" .
# Keep the panel's real UID and socket mount without serving HTTP.
compose -f - up -d --no-deps panel <<'YAML'
services:
  panel:
    entrypoint: [sleep]
    command: [infinity]
    ports: !reset []
    network_mode: none
    healthcheck: {disable: true}
YAML
[[ $(compose exec -T panel id -u) == 10001 ]]
compose exec -T panel test ! -e /run/browser/worker.sock
bash "$release/start.sh" browser || { compose logs browser; exit 1; }
id=$(compose ps -q browser)
docker inspect "$id" | jq -e '.[0] | .Config.User == "10001:10001" and
  ([.Mounts[] | select(.Type != "tmpfs") | .Destination] == ["/run/browser"]) and
  (.HostConfig | .NetworkMode == "none" and .Runtime == "jarvis-runsc" and .ReadonlyRootfs and
   .CapDrop == ["ALL"] and .Memory > 0 and .NanoCpus > 0 and .PidsLimit > 0)'
compose exec -T browser test -S /run/browser/worker.sock
compose exec -T panel /usr/bin/python3 -I - < tests/fixtures/r45_kitesurf.py
[[ $(docker inspect -f '{{.RestartCount}}' "$id") == 0 ]]
docker stats --no-stream --format 'Idle Kitesurf worker: {{.MemUsage}}' "$id"
sudo awk '{printf "Kitesurf worker cgroup peak: %.1f MiB\n", $1/1048576}' "/sys/fs/cgroup$(awk -F: '$1==0{print $3}' /proc/$(docker inspect -f '{{.State.Pid}}' "$id")/cgroup)/memory.peak"
bash "$release/start.sh" browser-off
remaining=$(compose ps -aq browser)
[[ -z $remaining ]]
compose exec -T panel test ! -e /run/browser/worker.sock
