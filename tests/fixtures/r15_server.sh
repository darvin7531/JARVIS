#!/usr/bin/env bash
# Disposable GitHub-hosted Docker Engine only; never point this at an operator's project.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
umask 077
project=r15-$(< /proc/sys/kernel/random/uuid)
export JARVIS_IMAGE=$project:release
export JARVIS_SERVER_CANARY=do-not-forward
workspace=/data/private/core
socket=/run/jarvis/core.sock
compose() { docker compose --env-file /dev/null -p "$project" -f deploy/server/compose.yaml "$@"; }
cleanup() {
    if (( $? != 0 )); then compose logs --tail 30 core >&2 || :; fi
    compose down -v
    docker image rm "$project:release" "$project:previous" >/dev/null
}
compose config --quiet
trap cleanup EXIT
for version in release previous; do
    docker build --network=none -t "$project:$version" -f deploy/server/Dockerfile "target/$version"
done
if cmp -s target/{release,previous}/jarvis; then
    echo 'Rollback requires two different binaries' >&2
    exit 1
fi

start() {
    JARVIS_IMAGE=$project:$1
    compose up -d --wait --wait-timeout 45 core
    cid=$(compose ps -q core)
    docker inspect "$cid" | jq -e '.[0] | .State.Health.Status == "healthy" and
        .HostConfig.NetworkMode == "none" and .HostConfig.ReadonlyRootfs and
        (.HostConfig.Privileged | not) and (.HostConfig.PortBindings | length == 0) and
        ([.Mounts[] | select(.Type != "tmpfs") | [.Type, .Destination, .RW]] == [["volume", "/data", true]])' >/dev/null
    compose exec -T core cat /usr/local/bin/jarvis | cmp - "target/$1/jarvis"
    compose exec -T core jarvis client --socket "$socket" ping
    compose exec -T core sh -ec '
        test "$(id -u)" = 10001
        grep -Eq "^NoNewPrivs:[[:space:]]+1$" /proc/1/status
        grep -Eq "^CapBnd:[[:space:]]+0+$" /proc/1/status
        test "$(stat -c %u:%a /run/jarvis)" = 10001:700
        test "$(stat -c %u:%a /run/jarvis/core.sock)" = 10001:600
        test "$(stat -c %u:%a /data/private/core)" = 10001:700
        test "$(stat -c %u:%a /data/private/core/worker.json)" = 10001:600
        test -z "${JARVIS_SERVER_CANARY+x}"
        test ! -e /run/secrets
        test ! -e /var/run/docker.sock
    '
}

remember() {
    local now
    now=$(date +%s)
    printf '{"host":"alpha","classification":"public","source":"%s","observed_at":%s,"expires_at":%s,"text":"%s"}' \
        "$1" "$now" "$((now + 3600))" "$1" | compose exec -T core sh -ec '
            cat > /run/jarvis/note.json
            jarvis memory add /data/private/core /run/jarvis/note.json
            rm /run/jarvis/note.json
        '
}
recall() {
    compose exec -T core jarvis memory search "$workspace" alpha "$1" |
        jq -e --arg note "$1" 'map(.text) == [$note]' >/dev/null
}

compose run --rm -T core setup "$workspace"
compose run --rm -T core doctor "$workspace"
compose run --rm -T --entrypoint cat core "$workspace/worker.json" |
    jq -e --arg root "$workspace" '.store == $root and .owners == []' >/dev/null
start release
compose stop core
[[ $(docker inspect -f '{{.State.ExitCode}}' "$cid") == 0 ]]

# Only the new CLI can bootstrap. Establish real prior-version state before updating.
start previous
remember before
compose stop core
compose run --rm -T --entrypoint tar core -C /data/private -cf - core |
    tar -tf - | grep -Fx core/worker.json
JARVIS_IMAGE=$project:release
compose run --rm -T core doctor "$workspace"
# Each one-shot container reuses PID 1, even after a killed backup.
compose run --rm -T --entrypoint sh core -ec '
    mkdir -m 700 /data/private/.jarvis-backup-1-0
    echo interrupted > /data/private/.jarvis-backup-1-0/marker
'
compose run --rm -T core backup "$workspace" /data/private/snapshot
compose run --rm -T --entrypoint cat core /data/private/.jarvis-backup-1-0/marker | grep -Fx interrupted
compose run --rm -T --entrypoint tar core -C /data/private -cf - snapshot |
    tar -tf - | grep -Fx snapshot/jarvis.sqlite3
start release
recall before
remember after
old=$cid
compose kill -s SIGKILL core
start release
[[ $cid == "$old" ]]
recall before
recall after
compose stop core
start previous
recall before
recall after
echo 'R15: install, update, interrupted restart and rollback passed'
