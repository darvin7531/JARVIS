#!/usr/bin/env bash
# Disposable GitHub-hosted Ubuntu runner only.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
umask 077
root=$(mktemp -d "${RUNNER_TEMP:?}/nodes.XXXXXXXX")
peer=/var/lib/jarvis-r12
cleanup() {
    if [[ -s $root/pid ]]; then
        local pid
        pid=$(sudo cat "$root/pid")
        sudo kill -CONT "$pid" || :
        sudo kill "$pid" || :
    fi
    if [[ -f $root/account ]]; then
        sudo systemctl stop "user-$(id -u jarvisnode).slice" || :
        sudo userdel jarvisnode
    fi
    if [[ -f $root/peer ]]; then sudo rm -rf -- "$peer"; fi
    rm -rf -- "$root"
}
trap cleanup EXIT

for key in host client wrong; do
    ssh-keygen -q -t ed25519 -N '' -f "$root/$key"
done
cat > "$root/node.json" <<'EOF'
{"version":1,"id":"lab","role":"server","capabilities":["heartbeat","memory_available_kib"]}
EOF
nodes() { timeout 15s target/debug/jarvis nodes "$@"; }
panel() {
    timeout 15s target/debug/jarvis panel-api "$1" "$root/secrets" \
        <<< "{\"op\":\"panel.node\",\"data\":$2}"
}
heartbeat='{"id":"lab","capability":"heartbeat"}'
memory='{"id":"lab","capability":"memory_available_kib"}'
refuse() {
    local rc=0
    panel "$1" "$2" > "$root/out" 2> "$root/err" || rc=$?
    [[ $rc == 1 && ! -s $root/err ]]
    jq -es --arg error "$3" '. == [{error:$error}]' "$root/out" > /dev/null
}
prepare() {
    local core=$root/$1
    target/debug/jarvis setup "$core" --panel-public > /dev/null
    install -m 600 "$root/$3" "$core/lab.key"
    jq --arg pin "$(cut -d' ' -f1,2 "$root/$2.pub")" \
        '.transport = {kind:"ssh",address:"127.0.0.1",port:18223,user:"jarvisnode",host_key:$pin}' \
        "$root/node.json" > "$core/lab.json"
    nodes enroll "$core" lab > /dev/null
    nodes queue "$core" lab heartbeat 30000 > /dev/null
}
# Enrollment and queueing must work before sshd exists.
prepare bad-pin wrong client
prepare bad-client host wrong
prepare valid host client

sudo useradd -M -d / -s /bin/sh jarvisnode
touch "$root/account"
sudo install -d -m 755 /run/sshd
sudo mkdir -m 755 "$peer"
touch "$root/peer"
sudo install -d -o jarvisnode -m 700 "$peer/node"
sudo install -o jarvisnode -m 600 "$root/node.json" "$peer/node/node.json"
sudo install -o root -m 755 target/debug/jarvis "$peer/jarvis"
sudo install -o root -m 644 "$root/client.pub" "$peer/keys"
cat > "$root/dispatch" <<'EOF'
#!/bin/sh
set -eu
umask 077
[ "${SSH_ORIGINAL_COMMAND:-}" = jarvis-node-v1 ] || exit 64
: > /var/lib/jarvis-r12/node/invoked
if [ -f /var/lib/jarvis-r12/node/drop ]; then
    /var/lib/jarvis-r12/jarvis nodes stdio /var/lib/jarvis-r12/node > /var/lib/jarvis-r12/node/lost
    exit 1
fi
exec /var/lib/jarvis-r12/jarvis nodes stdio /var/lib/jarvis-r12/node
EOF
sudo install -o root -m 755 "$root/dispatch" "$peer/dispatch"
cat > "$root/config" <<EOF
ListenAddress 127.0.0.1
Port 18223
HostKey $root/host
PidFile $root/pid
AllowUsers jarvisnode
UsePAM yes
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitTTY no
DisableForwarding yes
PermitUserRC no
AuthorizedKeysFile $peer/keys
ForceCommand $peer/dispatch
EOF
sudo /usr/sbin/sshd -f "$root/config"
timeout 5s bash -c 'until [[ -s $1 ]]; do sleep 0.02; done' _ "$root/pid"

printf '[127.0.0.1]:18223 %s\n' "$(cat "$root/host.pub")" > "$root/known_hosts"
rc=0
timeout 10s /usr/bin/ssh -F /dev/null -T -oBatchMode=yes -oIdentitiesOnly=yes \
    -oStrictHostKeyChecking=yes -oGlobalKnownHostsFile=/dev/null \
    -oUserKnownHostsFile="$root/known_hosts" -i "$root/client" -p 18223 \
    jarvisnode@127.0.0.1 unsupported </dev/null > "$root/out" 2> "$root/err" || rc=$?
[[ $rc == 64 && ! -s $root/out ]]
for core in "$root/bad-pin" "$root/bad-client"; do
    if nodes sync "$core" lab > "$root/out" 2> "$root/err"; then exit 1; fi
    test ! -s "$root/out"
    jq -es '. == [{"error":"node_offline"}]' "$root/err" > /dev/null
    nodes status "$core" lab | jq -e '
        .connected == false and .error == "node_offline" and (.commands | length == 1) and
        .commands[0].state == "queued" and .commands[0].value == null' > /dev/null
    nodes cancel "$core" lab 1 > /dev/null
    refuse "$core" "$heartbeat" node_offline
    sudo test ! -e "$peer/node/invoked"
done
core=$root/valid
refuse "$core" "$memory" node_busy
nodes status "$core" lab | jq -e '
    (.commands | length == 1) and .commands[0].state == "queued" and
    .commands[0].capability == "heartbeat"' > /dev/null
sudo test ! -e "$peer/node/invoked"
mv "$root/valid/lab.key" "$root/valid/original"
ln -s original "$root/valid/lab.key"
if nodes sync "$root/valid" lab > "$root/out" 2> "$root/err"; then exit 1; fi
test ! -s "$root/out"
jq -es '. == [{"error":"node_denied"}]' "$root/err" > /dev/null
sudo test ! -e "$peer/node/invoked"
unlink "$root/valid/lab.key"
mv "$root/valid/original" "$root/valid/lab.key"
nodes sync "$root/valid" lab > /dev/null
sudo test -f "$peer/node/invoked"
sudo test -s "$peer/node/endpoint.sqlite3"
nodes status "$root/valid" lab | jq -e '
    .connected == true and (.commands | length == 1) and
    .commands[0].state == "done" and .commands[0].value == 1'

# Only the trusted gateway invokes this Core operation, after approval and charge.
sudo rm "$peer/node/invoked"
touch "$core/local-only"
refuse "$core" "$heartbeat" local_only
rm "$core/local-only"
target/debug/jarvis backup "$core" "$root/snapshot" > /dev/null
refuse "$root/snapshot" "$heartbeat" restore_pending
refuse "$core" '{"id":"lab","capability":"heartbeat","command":"id"}' invalid_request
refuse "$core" '{"id":"lab","capability":1}' invalid_request
refuse "$core" '{"id":"desk","id":"lab","capability":"heartbeat"}' invalid_request
refuse "$core" '{"id":"lab","capability":"shell"}' node_denied
refuse "$core" '{"id":"../valid/lab","capability":"heartbeat"}' node_denied
jq '.id="desk" | .transport={kind:"unix",path:"/unused"}' "$core/lab.json" > "$core/desk.json"
nodes enroll "$core" desk > /dev/null
refuse "$core" '{"id":"desk","capability":"heartbeat"}' node_denied
nodes status "$core" desk | jq -e '.commands == []' > /dev/null
(
    flock -n 9
    refuse "$core" "$heartbeat" node_busy
) 9<"$core/lab.sync.lock"
nodes status "$core" lab | jq -e '.commands | length == 1' > /dev/null
sudo test ! -e "$peer/node/invoked"
panel "$core" "$heartbeat" | jq -es '. == [{ok:{id:"lab",capability:"heartbeat",value:1}}]'
sudo test -f "$peer/node/invoked"
panel "$core" "$memory" > "$root/sample"
nodes status "$core" lab | jq -e --slurpfile sample "$root/sample" '
    .commands[2] as $c | $c.state == "done" and ($c.value | type == "number") and
    $sample == [{ok:{id:"lab",capability:"memory_available_kib",value:$c.value}}]'

# Drop a real committed response. Only explicit CLI sync may recover that same read.
sudo touch "$peer/node/drop"
refuse "$core" "$heartbeat" node_offline
sudo test -s "$peer/node/lost"
sudo rm "$peer/node/drop" "$peer/node/invoked"
refuse "$core" "$heartbeat" node_busy
sudo test ! -e "$peer/node/invoked"
nodes sync "$core" lab > /dev/null
sudo cat "$peer/node/lost" > "$root/lost"
nodes status "$core" lab | jq -e --slurpfile lost "$root/lost" '
    (.commands | length == 4) and (.commands[3] | .state == "done" and
    .sequence == $lost[0].request.sequence and .observed_ms == $lost[0].observed_ms)'

# A listening socket without an SSH banner must not strand the client.
sudo kill -STOP "$(sudo cat "$root/pid")"
nodes queue "$root/valid" lab heartbeat 30000 > /dev/null
if nodes sync "$root/valid" lab > "$root/out" 2> "$root/err"; then exit 1; fi
test ! -s "$root/out"
jq -es '. == [{"error":"node_timeout"}]' "$root/err" > /dev/null
rc=0
pgrep -u "$UID" -f '^/usr/bin/ssh .* jarvis-node-v1$' > /dev/null || rc=$?
test "$rc" = 1
