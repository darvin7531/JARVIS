#!/usr/bin/env bash
# Disposable GitHub-hosted runner. Only the two inputs and the packaging recipe are mounted.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]
if cmp -s target/{previous,release}/jarvis; then
    echo 'Expected different previous and release binaries' >&2
    exit 1
fi
image=archlinux:base-devel-20250914.0.420821@sha256:c9d775751f4db6799ba3ea8dc5145bc55cc1a5a704668865a98a581889fa44ec
mkdir -p target/arch
docker run --rm -i --mount "type=bind,src=$PWD/target/arch,dst=/output" --platform linux/amd64 --network none --security-opt no-new-privileges \
    --mount "type=bind,src=$PWD/deploy/arch,dst=/recipe,readonly" \
    --mount "type=bind,src=$PWD/target/previous/jarvis,dst=/previous,readonly" \
    --mount "type=bind,src=$PWD/target/release/jarvis,dst=/release,readonly" \
    "$image" bash -seu -o pipefail <<'ARCH'
useradd -m -U jarvistest
home=/home/jarvistest
runtime=/run/user/$(id -u jarvistest)
install -d -o jarvistest -g jarvistest -m 700 "$runtime"
as_user() { runuser -u jarvistest -- env HOME="$home" XDG_RUNTIME_DIR="$runtime" "$@"; }
for input in previous release; do
    install -d -o jarvistest -g jarvistest "/build/$input"
    cd "/build/$input"
    install -m 644 /recipe/{PKGBUILD,jarvis.service} .
    install -m 755 "/$input" jarvis
    # Both Cargo manifests are 0.1.0; package the older commit as revision 1.
    if [[ $input == previous ]]; then sed -i 's/^pkgrel=2$/pkgrel=1/' PKGBUILD; fi
    as_user makepkg -g >> PKGBUILD
    as_user makepkg --noconfirm
done
cd /
unit=/usr/lib/systemd/user/jarvis.service
root=$home/.local/state/jarvis
install_version() {
    pacman -U --noconfirm "/build/$1/jarvis-0.1.0-$2-x86_64.pkg.tar.zst"
    [[ $(pacman -Q jarvis) == "jarvis 0.1.0-$2" ]]
    cmp "/$1" /usr/bin/jarvis
    cmp /recipe/jarvis.service "$unit"
    [[ $(stat -c %u:%a /usr/bin/jarvis) == 0:755 ]]
    [[ ! -e /usr/lib/systemd/user/default.target.wants/jarvis.service ]]
}
health_and_stop() {
    as_user timeout -k 2 20 bash -seu <<'USER'
[[ $EUID != 0 ]]
umask 077
runtime=$XDG_RUNTIME_DIR/jarvis
mkdir -p "$runtime"
socket=$runtime/daemon.sock
[[ ! -e $socket ]]
jarvis daemon --config "$HOME/.local/state/jarvis/worker.json" --socket "$socket" </dev/null &
pid=$!
trap 'kill -KILL "$pid" 2>/dev/null || :' EXIT
until [[ -S $socket ]]; do kill -0 "$pid"; sleep .05; done
jarvis client --socket "$socket" ping
[[ $(stat -c %u:%a "$socket") == "$EUID:600" ]]
grep -Eq '^CapEff:[[:space:]]+0+$' "/proc/$pid/status"
grep -Eq '^NoNewPrivs:[[:space:]]+1$' "/proc/$pid/status"
kill -TERM "$pid"
wait "$pid"
trap - EXIT
[[ ! -e $socket ]]
USER
    echo "$(pacman -Q jarvis): ping and clean stop passed"
}

install_version release 2
as_user systemd-analyze --user verify "$unit"
[[ $(systemctl --global is-enabled jarvis.service) == static ]]
as_user mkdir -p -m 700 "${root%/*}"
as_user jarvis setup "$root"
as_user jarvis doctor "$root"
[[ $(stat -c %U:%a "$root") == jarvistest:700 ]]
[[ $(stat -c %U:%a "$root/worker.json") == jarvistest:600 ]]
cp "$root/worker.json" /worker.original
health_and_stop

install_version previous 1
as_user jarvis memory alias "$root" alpha before
health_and_stop
install_version release 2
as_user jarvis doctor "$root"
as_user jarvis memory stale "$root" before
as_user jarvis memory alias "$root" alpha after
health_and_stop
install_version previous 1
as_user jarvis memory stale "$root" before
as_user jarvis memory stale "$root" after
health_and_stop
pacman -R --noconfirm jarvis
[[ ! -e /usr/bin/jarvis && ! -e $unit && -s $root/jarvis.sqlite3 && -s $root/memory.sqlite3 ]]
cmp /worker.original "$root/worker.json"
install -m644 /build/release/jarvis-0.1.0-2-x86_64.pkg.tar.zst /output/
echo 'Arch: install, upgrade, rollback and removal preserved jarvistest state'
ARCH
