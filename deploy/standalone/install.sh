#!/usr/bin/env bash
# Install only into a prefix controlled by the owner. Never start a service.
set -euo pipefail
umask 077
die() { printf '%s\n' "$1" >&2; exit 1; }
[[ $EUID != 0 ]] || die 'Run as the service owner, not root.'
prefix=${JARVIS_PREFIX:-"$HOME/.local"}
[[ $prefix = /* ]] || die 'Use an absolute JARVIS_PREFIX.'
mkdir -p -- "$prefix/bin" "$prefix/lib/jarvis"
for dir in "$prefix" "$prefix/bin" "$prefix/lib" "$prefix/lib/jarvis"; do
    [[ -O $dir && ! -L $dir && $(stat -c %a "$dir") =~ [0145][0145]$ ]] || die 'Unsafe installation directory.'
done
bundle=$(cd -- "$(dirname -- "$0")" && pwd -P)
if (( $# == 0 )); then
    id=$(<"$bundle/RELEASE")
    (cd "$bundle" && sha256sum --strict -c SHA256SUMS)
elif [[ $# == 2 && $1 == --activate ]]; then
    id=$2
else
    die 'usage: install.sh [--activate RELEASE]'
fi
[[ $id =~ ^jarvis-linux-x86_64-[0-9a-f]{40}$ ]] || die 'Invalid release.'
release="$prefix/lib/jarvis/$id"
link="$prefix/bin/jarvis"
if [[ -L $link ]]; then
    current=$(readlink -- "$link")
    [[ $current =~ ^\.\./lib/jarvis/jarvis-linux-x86_64-[0-9a-f]{40}/jarvis$ ]] || die 'Unmanaged symlink.'
elif [[ -e $link ]]; then
    die 'Unmanaged executable.'
fi
stage=$(mktemp -d "$prefix/lib/jarvis/.stage.XXXXXX")
swap=$(mktemp -d "$prefix/bin/.switch.XXXXXX")
trap 'rm -rf -- "$stage" "$swap"' EXIT
if (( $# == 0 )); then
    [[ ! -e $release && ! -L $release ]] || die 'Already installed. Use --activate RELEASE.'
    install -m700 "$bundle/jarvis" "$stage/"
    install -m600 "$bundle/RELEASE" "$bundle/SHA256SUMS" "$stage/"
    (cd "$stage" && sha256sum --strict -c SHA256SUMS)
    mv -Tn -- "$stage" "$release"
    [[ ! -d $stage ]] || die 'Concurrent installation.'
fi
[[ ! -L $release && -O $release && -x $release/jarvis && ! -L $release/jarvis && $(<"$release/RELEASE") == "$id" ]] || die 'Invalid installation.'
(cd "$release" && sha256sum --strict -c SHA256SUMS)
ln -s -- "../lib/jarvis/$id/jarvis" "$swap/jarvis"
mv -Tf -- "$swap/jarvis" "$link"
printf 'Active: %s (%s)\n' "$link" "$id"
