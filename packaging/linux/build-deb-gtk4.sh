#!/usr/bin/env bash
# Builds a Debian package of the native GTK4 client (no WebKit, no GTK3).
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
APP="$ROOT/apps/nuvio-gtk4"
VERSION="${VERSION:-0.1.0}"
ARCH="${ARCH:-amd64}"
OUT="${OUT:-$ROOT/dist}"
BIN="${BIN:-$APP/target/release/nuvio-gtk4}"
ENGINE="${ENGINE:-$APP/lib/nuvio-usenet}"
ICON="${ICON:-$ROOT/packaging/branding/nuvio-astra.png}"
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
[[ -f "$ICON" ]] || { echo "error: icon not found: $ICON" >&2; exit 1; }

PKG="$OUT/nuvio-gtk4_${VERSION}_${ARCH}"
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/lib/nuvio-gtk4" "$PKG/etc/ld.so.conf.d" "$PKG/usr/share/applications" "$PKG/usr/share/icons/hicolor/256x256/apps"

install -m 0755 "$BIN" "$PKG/usr/bin/nuvio-gtk4"
install -m 0755 "$ENGINE" "$PKG/usr/lib/nuvio-usenet"
if [[ -n "$WHISPER" ]]; then
  install -m 0644 "$WHISPER" "$PKG/usr/lib/nuvio-gtk4/libnuvio_whisper.so"
  printf '/usr/lib/nuvio-gtk4\n' > "$PKG/etc/ld.so.conf.d/nuvio-gtk4.conf"
fi
install -m 0644 "$ROOT/packaging/linux/nuvio-gtk4.desktop" "$PKG/usr/share/applications/nuvio-gtk4.desktop"
install -m 0644 "$ICON" "$PKG/usr/share/icons/hicolor/256x256/apps/nuvio-gtk4.png"

cat > "$PKG/DEBIAN/control" <<CONTROL
Package: nuvio-gtk4
Version: $VERSION
Section: video
Priority: optional
Architecture: $ARCH
Maintainer: Nuvio GTK4 <noreply@localhost>
Depends: libgtk-4-1, libmpv2 | libmpv1, libssl3, libegl1, libgl1
Conflicts: nuvio-astra
Replaces: nuvio-astra
Description: Nuvio GTK4 - native GTK4 client for Nuvio
 GTK4 + libmpv (mpv_render_context) client for Wayland and X11, with no WebKit and no GTK3.
CONTROL

mkdir -p "$OUT"
dpkg-deb --build --root-owner-group "$PKG" >/dev/null
echo "built $PKG.deb"
dpkg-deb --info "$PKG.deb" | sed -n '1,12p'
