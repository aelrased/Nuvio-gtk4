#!/usr/bin/env bash
# Builds libnuvio_whisper.so (the Whisper bridge for sync by the words spoken) from
# crates/nuvio-app/native/whisper_bridge.cpp + whisper.cpp at the pinned commit, into
# dist/whisper/libnuvio_whisper.so (bundled by packaging/linux when present).
#
# Usage (from any folder):
#   tools/build-whisper-bridge.sh [--out DIR]
#
# Compiler: ${CC:-cc} / ${CXX:-c++} (a C++17 compiler + git are the only requirements).
# The source list below is the verified CPU-only set for whisper.cpp @
# 96ec4d9823e9d0211944172da35f9f29134af990. The CMake route in
# crates/nuvio-app/native/README.md builds the same library.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
PIN="96ec4d9823e9d0211944172da35f9f29134af990"
BUILD="$ROOT/dist/whisper-build"
OUT="$ROOT/dist/whisper"
CC="${CC:-cc}"
CXX="${CXX:-c++}"

while (($#)); do
  case "$1" in
    --out) OUT="${2:-}"; shift 2 ;;
    -h|--help) echo "usage: $0 [--out DIR]"; exit 0 ;;
    *) echo "error: unknown argument: $1 (use --help)" >&2; exit 1 ;;
  esac
done

command -v "$CC" >/dev/null 2>&1 || { echo "error: C compiler not found: $CC" >&2; exit 1; }
command -v "$CXX" >/dev/null 2>&1 || { echo "error: C++ compiler not found: $CXX" >&2; exit 1; }
command -v git >/dev/null 2>&1 || { echo "error: git not found" >&2; exit 1; }

CPP_SRC="$BUILD/whisper-cpp"
if [[ ! -d "$CPP_SRC/.git" ]] || [[ "$(git -C "$CPP_SRC" rev-parse HEAD 2>/dev/null || true)" != "$PIN" ]]; then
  mkdir -p "$CPP_SRC"
  if [[ ! -d "$CPP_SRC/.git" ]]; then
    git -C "$CPP_SRC" init -q
    git -C "$CPP_SRC" remote add origin https://github.com/ggml-org/whisper.cpp.git
  fi
  git -C "$CPP_SRC" fetch --depth 1 origin "$PIN"
  git -C "$CPP_SRC" checkout -q FETCH_HEAD
fi

GEN="$BUILD/gen"
OBJ="$BUILD/obj"
mkdir -p "$GEN" "$OBJ" "$OUT"
{
  printf '#pragma once\n#define GGML_VERSION "0.14.0"\n#define GGML_COMMIT "96ec4d9"\n'
} > "$GEN/ggml-version.h"
{
  printf '#pragma once\n#define WHISPER_VERSION "1.9.6"\n'
} > "$GEN/whisper-version.h"

INC=(-I"$CPP_SRC/include" -I"$CPP_SRC/ggml/include" -I"$CPP_SRC/ggml/src" -I"$CPP_SRC/ggml/src/ggml-cpu" -I"$CPP_SRC/src" -I"$GEN")
DEFS=(-DGGML_USE_CPU -D_GNU_SOURCE -DWIN32_LEAN_AND_MEAN "-include$GEN/whisper-version.h")

C_SOURCES=(
  ggml/src/ggml.c ggml/src/ggml-alloc.c ggml/src/ggml-quants.c
  ggml/src/ggml-cpu/ggml-cpu.c ggml/src/ggml-cpu/quants.c ggml/src/ggml-cpu/arch/x86/quants.c
)
CPP_SOURCES=(
  src/whisper.cpp
  ggml/src/ggml.cpp ggml/src/ggml-backend.cpp ggml/src/ggml-backend-meta.cpp
  ggml/src/ggml-backend-reg.cpp ggml/src/ggml-opt.cpp ggml/src/gguf.cpp
  ggml/src/ggml-threading.cpp ggml/src/ggml-backend-dl.cpp
  ggml/src/ggml-cpu/ggml-cpu.cpp ggml/src/ggml-cpu/repack.cpp ggml/src/ggml-cpu/hbm.cpp
  ggml/src/ggml-cpu/traits.cpp ggml/src/ggml-cpu/binary-ops.cpp ggml/src/ggml-cpu/unary-ops.cpp
  ggml/src/ggml-cpu/vec.cpp ggml/src/ggml-cpu/ops.cpp ggml/src/ggml-cpu/llamafile/sgemm.cpp
  ggml/src/ggml-cpu/arch/x86/repack.cpp ggml/src/ggml-cpu/arch/x86/cpu-feats.cpp
  ggml/src/ggml-cpu/tiled/tiled.cpp ggml/src/ggml-cpu/tiled/tiled-kernel.cpp
  src/aneforge/whisper-aneforge.cpp
)

objects=()
index=0
for src in "${C_SOURCES[@]}"; do
  obj="$OBJ/c${index}-$(basename "$src" .c).o"; index=$((index + 1))
  echo "CC $src"
  (cd "$CPP_SRC" && "$CC" -O2 -std=gnu17 -fPIC "${DEFS[@]}" "${INC[@]}" -c "$src" -o "$obj")
  objects+=("$obj")
done
for src in "${CPP_SOURCES[@]}"; do
  obj="$OBJ/x${index}-$(basename "$src" .cpp).o"; index=$((index + 1))
  echo "CXX $src"
  (cd "$CPP_SRC" && "$CXX" -O2 -std=gnu++17 -fPIC "${DEFS[@]}" "${INC[@]}" -c "$src" -o "$obj")
  objects+=("$obj")
done
obj="$OBJ/x${index}-whisper_bridge.o"
echo "CXX crates/nuvio-app/native/whisper_bridge.cpp"
"$CXX" -O2 -std=gnu++17 -fPIC "${DEFS[@]}" "${INC[@]}" -c "$ROOT/crates/nuvio-app/native/whisper_bridge.cpp" -o "$obj"
objects+=("$obj")

so="$OUT/libnuvio_whisper.so"
"$CXX" -shared -o "$so" "${objects[@]}" -lm -lpthread
printf 'Built %s (%s bytes)\n' "$so" "$(wc -c < "$so" | tr -d ' ')"
if command -v sha256sum >/dev/null 2>&1; then
  printf 'sha256 %s\n' "$(sha256sum "$so" | cut -d' ' -f1)"
fi
echo "Packaging picks it up from dist/whisper (see packaging/linux/)."
