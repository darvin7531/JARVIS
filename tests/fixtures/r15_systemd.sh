#!/usr/bin/env bash
# Disposable hosted VM, separate login and user manager. Core is never a system service.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
[[ ! -e /usr/bin/jarvis && ! -L /usr/bin/jarvis ]]
user=jarvis-ci
sudo useradd --create-home --user-group "$user"
uid=$(id -u "$user")
home=/home/$user
root=$home/.local/state/jarvis
socket=/run/user/$uid/jarvis/daemon.sock
owner() { sudo -Hu "$user" env XDG_RUNTIME_DIR="/run/user/$uid" bash -ec 'cd "$HOME"; exec "$@"' _ "$@"; }
unit() { owner systemctl --user "$@"; }
cleanup() {
    unit stop jarvis.service || :
    sudo systemctl stop "user@$uid.service" || :
}
sudo install -m755 target/release/jarvis /usr/bin/jarvis
owner mkdir -p -m700 "$home/.config/systemd/user" "${root%/*}"
owner id
owner pwd
owner namei -l "${root%/*}"
sudo install -o "$user" -g "$user" -m644 deploy/arch/jarvis.service "$home/.config/systemd/user/jarvis.service"
if ! owner jarvis setup "$root"; then
    owner namei -l "$root/memory.sqlite3"
    owner ls -la "$root"
    owner jarvis doctor "$root" || :
    exit 1
fi
sudo systemctl start "user@$uid.service"
trap cleanup EXIT
unit daemon-reload
unit start jarvis.service
unit is-active jarvis.service
owner timeout 10 bash -ec 'until jarvis client --socket "$1" ping 2>/dev/null; do sleep .1; done' _ "$socket"
owner jarvis client --socket "$socket" status
pid=$(unit show -p MainPID --value jarvis.service)
[[ $pid -gt 1 && $(ps -o uid= -p "$pid" | tr -d " ") == "$uid" ]]
grep -Eq '^NoNewPrivs:[[:space:]]+1$' "/proc/$pid/status"
unit stop jarvis.service
owner test ! -e "$socket"
[[ $(unit show -p Result --value jarvis.service) == success ]]
owner jarvis doctor "$root"
echo 'systemd user manager: unprivileged start, ping, status and clean stop OK'
