#!/usr/bin/env bash
# VyseTV-style build-time bundling of the prebuilt Usenet engine.
# Downloads only at build/dev time, verifies SHA-256, unpacks into ./lib/vyse-usenet.
# The engine stays a separate process; no Go source is added to this project.
set -euo pipefail

BASE='https://gitlab.com/ayman707-ux/vysetv/-/raw/main/packages/vyse_usenet/binaries'
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$HERE/lib/vyse-usenet"
ARCH="${1:-$(uname -m)}"

case "$ARCH" in
  x86_64|amd64) FILE='vyse-usenet-linux-amd64.zip'; SHA='517f5c90e121cf9f122a354fce005383eae520e7430d2e5bf1a1dbd89605c9a0' ;;
  aarch64|arm64) FILE='vyse-usenet-linux-arm64.zip'; SHA='6aa6b6be5cb03cbca9d7694f8e40061cde32f05131d7f8bd8b64d118f842a648' ;;
  *) echo "No prebuilt engine for $ARCH; set NUVIO_USENET_ENGINE instead." >&2; exit 1 ;;
esac

if [[ -x "$DEST" ]]; then
  echo "Engine already bundled: $DEST"
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
echo "Downloading $FILE"
curl -fsSL --retry 3 -o "$TMP/$FILE" "$BASE/$FILE"
echo "$SHA  $TMP/$FILE" | sha256sum -c -
mkdir -p "$HERE/lib"
unzip -o -j "$TMP/$FILE" -d "$HERE/lib"
chmod 755 "$DEST"
echo "Bundled: $DEST"
