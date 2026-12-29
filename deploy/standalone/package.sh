#!/usr/bin/env bash
# Package the already built executable, never the contents of a workspace.
set -euo pipefail
[[ $# == 3 && $2 =~ ^[0-9a-f]{40}$ && -x $1 ]] || { echo 'usage: package.sh BINARY COMMIT OUT_DIR' >&2; exit 2; }
name=jarvis-linux-x86_64-$2
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/$name/docs" "$3"
install -m755 "$1" "$stage/$name/jarvis"
install -m755 deploy/standalone/install.sh "$stage/$name/"
install -m644 README.md Cargo.lock "$stage/$name/"
install -m644 docs/*.md "$stage/$name/docs/"
printf '%s\n' "$name" > "$stage/$name/RELEASE"
(cd "$stage/$name" && sha256sum jarvis RELEASE > SHA256SUMS)
tar -C "$stage" -czf "$3/$name.tar.gz" "$name"
