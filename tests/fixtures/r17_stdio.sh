#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
project="ci-r17-${GITHUB_RUN_ID}-${GITHUB_RUN_ATTEMPT}-$$"
export JARVIS_IMAGE="$project:stdio"
compose() { docker compose --env-file /dev/null -p "$project" -f deploy/web/compose.yaml "$@"; }
trap 'compose down -v; docker image rm "$JARVIS_IMAGE"; rm -rf "$work"' EXIT
trap 'compose ps; compose logs --tail 20 stdio' ERR
mkdir "$work/speech"
cp -r web deploy/web/Dockerfile target/debug/jarvis "$work/"
docker build -t "$JARVIS_IMAGE" "$work"
# Like start.sh init, the first mount is by a one-off panel container.
compose run --rm -T --no-deps --entrypoint sh panel -ec 'echo sentinel > /data/private/fixture'
compose up -d --wait --wait-timeout 60 stdio
worker=$(compose ps -q stdio)
docker inspect "$worker" | jq -e '.[0] | .Config.User == "10001:10001" and
  ([.Mounts[] | select(.Type != "tmpfs") | .Destination] == ["/run/stdio"]) and
  (.HostConfig | .NetworkMode == "none" and .ReadonlyRootfs and .CapDrop == ["ALL"] and
    (.SecurityOpt | any(startswith("no-new-privileges"))) and
    .Memory > 0 and .NanoCpus > 0 and .PidsLimit > 0)'
compose run --rm -T --no-deps -e PANEL_ONLY=sentinel --entrypoint /usr/bin/python3 panel -I - < tests/fixtures/r17_stdio.py
[[ $(docker inspect -f '{{.RestartCount}}' "$worker") == 0 ]]
docker top "$worker" -eo pid,args | awk '/server\.(py|js)/ {exit 1}'
