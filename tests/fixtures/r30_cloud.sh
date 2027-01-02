#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $EUID != 0 ]]
cd "$(dirname "$0")/../.."
umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Rust resolves the absolute name; curl pins the undotted name and clears its environment.
printf '127.0.0.1 localhost\n203.0.114.30 cloud.example cloud.example. museum.example museum.example. api.telegram.org api.telegram.org.\n' > "$work/hosts"
key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
openssl req -x509 "${key[@]}" -days 1 -subj /CN=R30-CA -keyout "$work/ca.key" -out "$work/ca.pem"
openssl req -new "${key[@]}" -subj /CN=cloud.example -keyout "$work/peer.key" \
    -addext subjectAltName=DNS:cloud.example,DNS:museum.example,DNS:api.telegram.org |
    openssl x509 -req -days 1 -copy_extensions copy -CA "$work/ca.pem" -CAkey "$work/ca.key" \
        -set_serial 2 -out "$work/peer.pem"

# A fresh network with only lo, no veth or default route. Port policy is per netns.
sudo -n unshare --net --mount --propagation private bash -euc '
    ip link set lo up
    ip addr add 203.0.114.30/32 dev lo
    sysctl -q -w net.ipv4.ip_unprivileged_port_start=443
    mount --bind "$1/hosts" /etc/hosts
    mount --bind "$1/ca.pem" /etc/ssl/certs/ca-certificates.crt
    exec setpriv --reuid="$SUDO_UID" --regid="$SUDO_GID" --clear-groups --no-new-privs \
        env -i HOME="$2" PATH="$PATH" LANG=C.UTF-8 RUNNER_ENVIRONMENT="$3" \
        "$4" tests/fixtures/r30_cloud.py "$1"
' bash "$work" "$HOME" "$RUNNER_ENVIRONMENT" "$(command -v python3)"
