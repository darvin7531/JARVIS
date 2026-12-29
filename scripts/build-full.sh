#!/usr/bin/env bash
# Build the committed Linux release and the optional desktop binaries, not model weights.
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")/.."
die() { printf '%s\n' "$1" >&2; exit 1; }
[[ $(uname -sm) == 'Linux x86_64' && $EUID != 0 ]] || die 'Use a non-root Linux x86-64 build account.'
for tool in git cargo curl cmake ninja g++ tar sha256sum; do
    command -v "$tool" >/dev/null || die "Missing build tool: $tool"
done
git diff --quiet HEAD -- || die 'Commit tracked changes first. This build uses HEAD.'
revision=$(git rev-parse HEAD)
mkdir -p dist
out="$PWD/dist/$revision"
[[ ! -e $out && ! -L $out ]] || die "Output already exists: $out"
work=$(mktemp -d "$PWD/dist/.build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export TMPDIR="$work" JARVIS_REVISION="$revision" CARGO_BUILD_JOBS=1 CARGO_INCREMENTAL=0
unset JARVIS_R07_CI JARVIS_R08_CI CARGO_TARGET_DIR
mkdir "$work/src" "$work/out"
git archive "$revision" | tar -x -C "$work/src"
cd "$work/src"
cargo build --locked --release --bin jarvis --target-dir target
target/release/jarvis --version | grep -F "$revision"
bash deploy/standalone/package.sh target/release/jarvis "$revision" "$work/out"
CMAKE_BUILD_PARALLEL_LEVEL=1 bash native/listen/build.sh "$work/speech"
bash native/speak/build.sh "$work/speech"
tar -C "$work/speech" -czf "$work/out/jarvis-speech-linux-x86_64-$revision.tar.gz" bin lib share
tar -czf "$work/out/jarvis-web-$revision.tar.gz" web -C deploy/web Dockerfile
cp deploy/web/{compose.yaml,start.sh} "$work/out/"
(cd "$work/out" && sha256sum -- *.tar.gz compose.yaml start.sh > SHA256SUMS)
du -sh "$work"
mv -Tn -- "$work/out" "$out"
[[ ! -d $work/out ]] || die 'Concurrent publication; existing output preserved.'
printf 'Release and optional speech helpers: %s\n' "$out"
