#!/usr/bin/env bash
# Builds an AppImage of the native GTK4 client.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
APP="$ROOT/apps/nuvio-gtk4"
BIN="${BIN:-$APP/target/release/nuvio-gtk4}"
ENGINE="${ENGINE:-$APP/lib/nuvio-usenet}"
ICON="${ICON:-$ROOT/packaging/branding/nuvio-astra.png}"
OUT="${OUT:-$ROOT/dist}"
VERSION="${VERSION:-0.1.0}"
ARCH="${ARCH:-$(uname -m)}"
TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
# Optional Whisper bridge (sync by the words spoken; tools/build-whisper-bridge.sh):
# $WHISPER, then dist/whisper, then the release target dir. Bundled only when found.
WHISPER="${WHISPER:-}"
if [[ -z "$WHISPER" ]]; then
  for candidate in "$ROOT/dist/whisper/libnuvio_whisper.so" "$APP/target/release/libnuvio_whisper.so"; do
    [[ -f "$candidate" ]] && { WHISPER="$candidate"; break; }
  done
fi
if [[ -n "$WHISPER" && ! -f "$WHISPER" ]]; then
  echo "error: libnuvio_whisper.so not found: $WHISPER" >&2; exit 1
fi
if [[ -z "$WHISPER" ]]; then
  echo "warning: libnuvio_whisper.so not found: sync by the words spoken will be unavailable" >&2
fi

[[ -x "$BIN" ]] || { echo "error: build first: cargo build --manifest-path $APP/Cargo.toml --release" >&2; exit 1; }
[[ -x "$ENGINE" ]] || { echo "error: Usenet engine not found: $ENGINE (run scripts/bundle_usenet_engine.sh)" >&2; exit 1; }
[[ -n "$TOOL" ]] || { echo "error: appimagetool not found (set APPIMAGETOOL or install it)" >&2; exit 1; }

APPDIR="$OUT/NuvioAstra.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
install -m 0755 "$BIN" "$APPDIR/usr/bin/nuvio-gtk4"
install -m 0755 "$ENGINE" "$APPDIR/usr/lib/nuvio-usenet"
if [[ -n "$WHISPER" ]]; then
  install -m 0644 "$WHISPER" "$APPDIR/usr/lib/libnuvio_whisper.so"
fi
install -m 0644 "$ROOT/packaging/linux/nuvio-gtk4.desktop" "$APPDIR/nuvio-gtk4.desktop"
install -m 0644 "$ROOT/packaging/linux/nuvio-gtk4.desktop" "$APPDIR/usr/share/applications/nuvio-gtk4.desktop"
install -m 0644 "$ICON" "$APPDIR/nuvio-astra.png"
install -m 0644 "$ICON" "$APPDIR/usr/share/icons/hicolor/256x256/apps/nuvio-astra.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export NUVIO_WHISPER_LIB="${NUVIO_WHISPER_LIB:-$HERE/usr/lib/libnuvio_whisper.so}"
exec "$HERE/usr/bin/nuvio-gtk4" "$@"
RUN
chmod +x "$APPDIR/AppRun"
mkdir -p "$OUT"
ARCH="$ARCH" "$TOOL" "$APPDIR" "$OUT/NuvioAstra-${VERSION}-${ARCH}.AppImage"
echo "built $OUT/NuvioAstra-${VERSION}-${ARCH}.AppImage"
