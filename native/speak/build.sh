#!/usr/bin/env bash
# Linux x86-64 CPU build. No model download or system-wide library install.
set -euo pipefail
[[ $# == 1 && -n $1 && $(uname -sm) == 'Linux x86_64' ]]
root=$1
src=$(dirname -- "$0")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
fetch() { curl --proto '=https' -fsSL --retry 3 --max-time 180 -o "$work/$2" "$1"; }

version=1.23.2
ort=onnxruntime-linux-x64-$version
fetch "https://github.com/microsoft/onnxruntime/releases/download/v$version/$ort.tgz" ort.tgz
(cd "$work" && sha256sum --check --status <<< '1fa4dcaef22f6f7d5cd81b28c2800414350c10116f5fdd46a2160082551c5f9b  ort.tgz')
tar -xzf "$work/ort.tgz" -C "$work"

rev=67175af735efeefda3d33751634ef997e272413d
base=https://raw.githubusercontent.com/supertone-oss-archive/supertonic/$rev
fetch "$base/LICENSE" Supertonic-MIT
fetch "$base/cpp/helper.h" helper.h
fetch "$base/cpp/helper.cpp" helper.cpp
# Reject oversized predictions before allocating latents. Round like getLatentMask (upstream #196).
grep -q 'float wav_len_max =' "$work/helper.cpp"
sed '/float wav_len_max =/c\
    const float seconds = duration.at(0);\
    if (!(seconds * sample_rate_ >= 1 && seconds <= 30)) throw std::runtime_error("duration");\
    const int64_t wav_len_max = static_cast<int64_t>(seconds * sample_rate_);' \
    "$work/helper.cpp" > "$work/bounded.cpp"

"${CXX:-g++}" -std=c++17 -O2 -pthread -I"$work" -I"$work/$ort/include" \
    "$src/speak.cpp" "$work/bounded.cpp" -L"$work/$ort/lib" -lonnxruntime \
    -Wl,-rpath,'$ORIGIN/../lib/jarvis-speak' -o "$work/jarvis-speak"
lib=$root/lib/jarvis-speak
mkdir -p "$root/bin" "$lib"
install -m 644 "$work/Supertonic-MIT" "$work/$ort/"{LICENSE,ThirdPartyNotices.txt} "$lib/"
install -m 755 "$work/$ort/lib/libonnxruntime.so.$version" "$lib/libonnxruntime.so.1"
install -m 755 "$work/jarvis-speak" "$root/bin/jarvis-speak"
