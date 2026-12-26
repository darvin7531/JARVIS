#!/usr/bin/env bash
# Disposable hosted runner only. The client can request two fixed observations.
set -euo pipefail
: "${RUNNER_TEMP:?}"
root=$(mktemp -d "$RUNNER_TEMP/ssh.XXXXXXXX")
cleanup() {
    if [[ -f "$root/pid" ]]; then sudo kill "$(cat "$root/pid")" || :; fi
    if [[ -f "$root/account" ]]; then
        sudo systemctl stop "user-$(id -u jarvisprobe).slice"
        sudo userdel jarvisprobe
    fi
    sudo rm -f /run/sshd/jarvis-probe-read /run/sshd/jarvis-probe-keys
    rm -rf -- "$root"
}
trap cleanup EXIT
unit=jarvis-r08-probe.service
for key in host client wrong; do
    ssh-keygen -q -t ed25519 -N '' -f "$root/$key"
done
cat > "$root/read" <<'EOF'
#!/bin/sh
set -eu
unit=jarvis-r08-probe.service
case "$SSH_ORIGINAL_COMMAND" in
    status) exec /usr/bin/systemctl show "$unit" -p InvocationID,ActiveState,MainPID ;;
    logs) id=$(/usr/bin/systemctl show "$unit" -p InvocationID --value)
          exec /usr/bin/journalctl --no-pager --quiet -o cat -n 8 "_SYSTEMD_UNIT=$unit" "_SYSTEMD_INVOCATION_ID=$id" MESSAGE=jarvis-r08-ready ;;
    *) exit 1 ;;
esac
EOF
chmod 700 "$root/read"
# Isolate the fixture account from runner files while allowing journal reads.
sudo useradd -M -d / -s /bin/sh -G systemd-journal jarvisprobe
touch "$root/account"
sudo install -d -m 755 /run/sshd
sudo install -o root -m 755 "$root/read" /run/sshd/jarvis-probe-read
sudo install -o root -m 644 "$root/client.pub" /run/sshd/jarvis-probe-keys
cat > "$root/config" <<EOF
ListenAddress 127.0.0.1
Port 18222
HostKey $root/host
PidFile $root/pid
AllowUsers jarvisprobe
UsePAM yes
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitEmptyPasswords no
PermitTTY no
DisableForwarding yes
PermitUserRC no
AuthorizedKeysFile /run/sshd/jarvis-probe-keys
ForceCommand /run/sshd/jarvis-probe-read
EOF
sudo /usr/sbin/sshd -f "$root/config"
probe() {
    target/debug/jarvis diagnose ssh "$RUNNER_TEMP/inventory.json" "$root" "$1"
}
pin() { printf '[127.0.0.1]:18222 %s\n' "$(cat "$root/$1.pub")" > "$root/known_hosts"; }
pin wrong
if probe 5000 > "$root/out" 2> "$root/err"; then exit 1; fi
test ! -s "$root/out"
jq -e '.error == "diagnostic_denied"' "$root/err"
pin host
if ssh -F /dev/null -oBatchMode=yes -oIdentitiesOnly=yes -oStrictHostKeyChecking=yes \
    -oGlobalKnownHostsFile=/dev/null -oUserKnownHostsFile="$root/known_hosts" \
    -i "$root/client" -p 18222 jarvisprobe@127.0.0.1 unsupported; then exit 1; fi
probe 5000 | jq -e --arg id "$(systemctl show "$unit" -p InvocationID --value)" \
    '.verdict == "PASS" and .invocation == $id and .logs == ["jarvis-r08-ready"]'
if probe 0 > "$root/out" 2> "$root/err"; then exit 1; fi
test ! -s "$root/out"
jq -e '.error == "diagnostic_timeout"' "$root/err"
