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
{"version":1,"id":"lab","role":"server","capabilities":["heartbeat"]}
EOF
nodes() { timeout 15s target/debug/jarvis nodes "$@"; }
prepare() {
    local core=$root/$1
    mkdir -m 700 "$core"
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
    sudo test ! -e "$peer/node/invoked"
done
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

# A listening socket without an SSH banner must not strand the client.
sudo kill -STOP "$(sudo cat "$root/pid")"
nodes queue "$root/valid" lab heartbeat 30000 > /dev/null
if nodes sync "$root/valid" lab > "$root/out" 2> "$root/err"; then exit 1; fi
test ! -s "$root/out"
jq -es '. == [{"error":"node_timeout"}]' "$root/err" > /dev/null
rc=0
pgrep -u "$UID" -f '^/usr/bin/ssh .* jarvis-node-v1$' > /dev/null || rc=$?
test "$rc" = 1
