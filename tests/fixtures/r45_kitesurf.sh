#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $EUID != 0 ]]
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
export COMPOSE_PROJECT_NAME="ci-browser-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT" JARVIS_IMAGE="jarvis-browser-panel:$GITHUB_RUN_ID"
compose() { docker compose --env-file /dev/null -f deploy/web/compose.yaml --profile browser "$@"; }
trap 'compose down -v; rm -rf "$work"' EXIT
# A dedicated runtime; never grant a sandbox access to arbitrary host sockets.
curl -fsSL --retry 2 -o "$work/gvisor.tbz" https://github.com/gvisor/gvisor/releases/download/release-20261230.0/gvisor-x86_64.tar.bz2
printf '%s  %s\n' 40cd313d09ae62d9b92e389b19686d29506768c5ac1b175b2a058f992e87cd37 "$work/gvisor.tbz" | sha256sum -c -
tar -xjf "$work/gvisor.tbz" --wildcards -C "$work" '*/runsc'
sudo install -m755 "$work"/*/runsc /usr/local/bin/runsc
sudo /usr/local/bin/runsc install --runtime=jarvis-runsc -- --host-uds=create
sudo systemctl restart docker
# Only the panel's Python side is needed here; r16_compose exercises the full build.
mkdir "$work/speech"
cp -r web deploy/web/Dockerfile "$work/"
touch "$work/jarvis"
docker build -q -t "$JARVIS_IMAGE" "$work"
compose run --rm -T --no-deps --entrypoint true panel
compose build browser
compose up -d --wait --wait-timeout 60 browser || { compose logs browser; exit 1; }
id=$(compose ps -q browser)
docker inspect "$id" | jq -e '.[0] | .Config.User == "10001:10001" and
  ([.Mounts[] | select(.Type != "tmpfs") | .Destination] == ["/run/browser"]) and
  (.HostConfig | .NetworkMode == "none" and .Runtime == "jarvis-runsc" and .ReadonlyRootfs and
   .CapDrop == ["ALL"] and .Memory > 0 and .NanoCpus > 0 and .PidsLimit > 0)'
compose run --rm -T --no-deps --entrypoint /usr/bin/python3 panel -I - < tests/fixtures/r45_kitesurf.py
[[ $(docker inspect -f '{{.RestartCount}}' "$id") == 0 ]]
