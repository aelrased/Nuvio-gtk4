#!/usr/bin/env bash
# Build-time bundling of the prebuilt Nuvio Usenet engine (NuvioMedia/nuvio-usenet-engine).
# Downloads only at build/dev time, verifies SHA-256, installs into ./lib/nuvio-usenet.
# The engine stays a separate process; no Go source is added to this project.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASE='https://github.com/NuvioMedia/nuvio-usenet-engine/releases/download/usenet-desktop-7aa1cabcf859a259'

if [[ $# -gt 0 ]]; then
  TARGET="$1"
else
  OS="$(uname -s)"
  ARCH="$(uname -m)"
  case "$OS:$ARCH" in
    Linux:x86_64|Linux:amd64) TARGET='linux-x64' ;;
    Darwin:arm64|Darwin:aarch64) TARGET='macos-arm64' ;;
    Darwin:x86_64) TARGET='macos-x64' ;;
    MINGW*:x86_64|MSYS*:x86_64|CYGWIN*:x86_64) TARGET='windows-x64' ;;
    *) echo "No prebuilt engine for $OS/$ARCH; pass one of: linux-x64 macos-arm64 macos-x64 windows-x64" >&2; exit 1 ;;
  esac
fi

case "$TARGET" in
  linux-x64)
    FILE='nuvio-usenet-linux-x64'
    SHA='e9afe46ed82743dda1976c0971f44d220573febda83e2fbd7dcf23740914e6c4'
    DEST="$HERE/lib/nuvio-usenet" ;;
  macos-arm64)
    FILE='nuvio-usenet-macos-arm64'
    SHA='78634a5a019e4063f96be39cb789e1208cb11a40800460aa0cb7d01ab9f4dd90'
    DEST="$HERE/lib/nuvio-usenet" ;;
  macos-x64)
    FILE='nuvio-usenet-macos-x64'
    SHA='4a59200b0e5eccbba2ba269e12ac9270a892147b0f2a46ef5337da96cfe17d15'
    DEST="$HERE/lib/nuvio-usenet" ;;
  windows-x64)
    FILE='nuvio-usenet-windows-x64.exe'
    SHA='5e475c328efb57213430f89d19da590d105f40e0a8ad0f45dd4abb2c2c19a1f6'
    DEST="$HERE/lib/nuvio-usenet.exe" ;;
  *) echo "Unknown target: $TARGET (use linux-x64, macos-arm64, macos-x64 or windows-x64)" >&2; exit 1 ;;
esac

if [[ -x "$DEST" && "$TARGET" != 'windows-x64' ]]; then
  echo "Engine already bundled: $DEST"
  exit 0
fi
if [[ "$TARGET" == 'windows-x64' && -f "$DEST" ]]; then
  echo "Engine already bundled: $DEST"
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
echo "Downloading $FILE"
curl -fsSL --retry 3 -o "$TMP/$FILE" "$BASE/$FILE"
if command -v sha256sum >/dev/null 2>&1; then
  echo "$SHA  $TMP/$FILE" | sha256sum -c -
else
  echo "$SHA  $TMP/$FILE" | shasum -a 256 -c -
fi
mkdir -p "$HERE/lib"
install -m 0755 "$TMP/$FILE" "$DEST"
echo "Bundled: $DEST"
