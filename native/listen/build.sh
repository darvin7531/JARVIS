#!/usr/bin/env bash
# Linux x86-64. Installs only the listener and its runtime, never the models.
set -euo pipefail
[[ $# == 1 && -n $1 && $(uname -sm) == 'Linux x86_64' ]]
src=$(cd "$(dirname "$0")" && pwd)
root=$(realpath -m "$1")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
fetch() { curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 --max-time 300 "$1" -o "$2"; }
rev=fcdf11ce393741db1bf7a84c9d3b6d74c6684866 # transcribe.cpp v0.6.0
fetch "https://codeload.github.com/handy-computer/transcribe.cpp/tar.gz/$rev" stt.tar.gz
fetch https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/onnxruntime-linux-x64-1.22.0.tgz ort.tar.gz
printf '%s  ort.tar.gz\n' 8344d55f93d5bc5021ce342db50f62079daf39aaafb5d311a451846228be49b3 | sha256sum --check
mkdir stt ort
tar -xzf stt.tar.gz -C stt --strip-components=1
tar -xzf ort.tar.gz -C ort --strip-components=1
cmake -G Ninja -S "$src" -B build -DDEPS="$work" -DCMAKE_BUILD_TYPE=Release \
    -DTRANSCRIBE_BUILD_TESTS=OFF -DTRANSCRIBE_BUILD_EXAMPLES=OFF -DTRANSCRIBE_BUILD_TOOLS=OFF \
    -DTRANSCRIBE_BUILD_SHARED=OFF -DTRANSCRIBE_USE_SYSTEM_BLAS=OFF -DGGML_NATIVE=OFF
cmake --build build --parallel "${CMAKE_BUILD_PARALLEL_LEVEL:-2}" --target jarvis-listen
cmake --install build --prefix "$root" --component listener
