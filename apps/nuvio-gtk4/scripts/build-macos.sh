#!/usr/bin/env bash
# Builds Nuvio GTK4 as a macOS .app bundle and .dmg. macOS only.
#
# Requirements (Homebrew): gtk4, libmpv (mpv), librsvg, pkgconf; plus Rust (stable) and Xcode
# command line tools. The Usenet engine is downloaded and verified by build.rs (nuvio-usenet,
# macOS arm64/x64). The P2P engine is reused from NuvioDesktop's universal libnuvio_engine.dylib.
#
# Environment:
#   NUVIO_LIBMPV              path to libmpv.2.dylib (default: Homebrew mpv)
#   NUVIO_ENGINE_DYLIB        path to libnuvio_engine.dylib (default: fetched from NuvioDesktop)
#   NUVIO_MACOS_SIGNING_IDENTITY  codesign identity (default: "-" ad-hoc)
#   NUVIO_MACOS_NOTARY_PROFILE    keychain profile for `xcrun notarytool` (optional)
#   OUT                       output directory (default: <repo>/dist/macos)
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: macOS bundles can only be built on macOS." >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP="$SCRIPT_DIR/.."
ROOT="$(cd "$APP/../.." && pwd)"
OUT="${OUT:-$ROOT/dist/macos}"
ARCH="$(uname -m)"
case "$ARCH" in
  arm64|x86_64) ;;
  *) echo "error: unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
esac
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$APP/Cargo.toml" | head -1)"
VERSION="${VERSION:-0.1.0}"

for tool in cargo pkg-config otool install_name_tool codesign hdiutil; do
  command -v "$tool" >/dev/null 2>&1 || { echo "error: missing required tool: $tool" >&2; exit 1; }
done

BREW_PREFIX=""
if command -v brew >/dev/null 2>&1; then
  BREW_PREFIX="$(brew --prefix)"
fi

# ---- libmpv ------------------------------------------------------------------------------------
if [[ -n "${NUVIO_LIBMPV:-}" && -f "$NUVIO_LIBMPV" ]]; then
  LIBMPV="$NUVIO_LIBMPV"
else
  LIBMPV=""
  for candidate in \
    "${BREW_PREFIX:+$BREW_PREFIX/lib/libmpv.2.dylib}" \
    "${BREW_PREFIX:+$BREW_PREFIX/opt/mpv/lib/libmpv.2.dylib}" \
    /opt/homebrew/lib/libmpv.2.dylib \
    /usr/local/lib/libmpv.2.dylib \
    /opt/local/lib/libmpv.2.dylib \
    /opt/local/opt/mpv/lib/libmpv.2.dylib; do
    [[ -n "$candidate" && -f "$candidate" ]] && { LIBMPV="$candidate"; break; }
  done
fi
[[ -n "$LIBMPV" && -f "$LIBMPV" ]] || {
  echo "error: libmpv.2.dylib not found. Install it with: brew install mpv (or: sudo port install mpv)" >&2
  echo "       or point NUVIO_LIBMPV at a libmpv.2.dylib (e.g. from NuvioDesktop's macOS runtime)." >&2
  exit 1
}
LIBMPV_DIR="$(dirname "$LIBMPV")"

# ---- P2P engine (libnuvio_engine.dylib, universal, from NuvioDesktop) ---------------------------
ENGINE_DYLIB="${NUVIO_ENGINE_DYLIB:-$APP/lib/libnuvio_engine.dylib}"
ENGINE_SHA="2fe88f051f13f0677693c05a5cd775a19e3e54a7eafd6ee95f8a3d640a9541ba"
ENGINE_URL="https://raw.githubusercontent.com/NuvioMedia/NuvioDesktop/1e3982b6aa5bca5b198fbd56c2077d58a1dcedae/composeApp/src/desktopMain/native/macos/engine/libnuvio_engine.dylib"
if [[ ! -f "$ENGINE_DYLIB" ]]; then
  mkdir -p "$(dirname "$ENGINE_DYLIB")"
  echo "Downloading libnuvio_engine.dylib (NuvioDesktop)"
  if curl -fsSL --retry 3 -o "$ENGINE_DYLIB" "$ENGINE_URL" &&
     echo "$ENGINE_SHA  $ENGINE_DYLIB" | shasum -a 256 -c -; then
    :
  else
    rm -f "$ENGINE_DYLIB"
    echo "warning: libnuvio_engine.dylib unavailable; P2P/torrent playback will be disabled." >&2
  fi
fi

# ---- Build -------------------------------------------------------------------------------------
echo "Building nuvio-gtk4 $VERSION ($ARCH)"
cargo build --manifest-path "$APP/Cargo.toml" --release
macos_bin="$APP/target/release/nuvio-gtk4"
[[ -x "$macos_bin" ]] || { echo "error: built binary not found: $macos_bin" >&2; exit 1; }
usenet_engine="$APP/lib/nuvio-usenet"
[[ -x "$usenet_engine" ]] || { echo "error: Usenet engine not found: $usenet_engine" >&2; exit 1; }

# ---- .app skeleton -----------------------------------------------------------------------------
BUNDLE="$OUT/NuvioGTK4.app"
rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources/lib" "$BUNDLE/Contents/Resources/share" "$BUNDLE/Contents/Frameworks"
install -m 0755 "$macos_bin" "$BUNDLE/Contents/MacOS/nuvio-gtk4"
install -m 0755 "$usenet_engine" "$BUNDLE/Contents/MacOS/nuvio-usenet"

sed "s/@VERSION@/$VERSION/g" "$ROOT/packaging/macos/Info.plist.in" > "$BUNDLE/Contents/Info.plist"
printf 'APPL????' > "$BUNDLE/Contents/PkgInfo"

# ---- Icon (.icns) ------------------------------------------------------------------------------
ICON_SRC="$ROOT/packaging/branding/nuvio-astra.png"
if [[ -f "$ICON_SRC" ]]; then
  ICONSET="$(mktemp -d)/nuvio-gtk4.iconset"
  mkdir -p "$ICONSET"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$BUNDLE/Contents/Resources/nuvio-gtk4.icns"
  rm -rf "$(dirname "$ICONSET")"
fi

# ---- GTK runtime data: schemas, icons, gdk-pixbuf loaders --------------------------------------
GTK_PREFIX="$(pkg-config --variable=prefix gtk4)"
GTK_SHARE="$GTK_PREFIX/share"
SCHEMAS_OUT="$BUNDLE/Contents/Resources/share/glib-2.0/schemas"
mkdir -p "$SCHEMAS_OUT"
for pc in gtk4 glib-2.0 gdk-pixbuf-2.0; do
  prefix="$(pkg-config --variable=prefix "$pc" 2>/dev/null || true)"
  if [[ -n "$prefix" && -d "$prefix/share/glib-2.0/schemas" ]]; then
    cp -R "$prefix/share/glib-2.0/schemas/." "$SCHEMAS_OUT/"
  fi
done
if command -v glib-compile-schemas >/dev/null 2>&1; then
  glib-compile-schemas "$SCHEMAS_OUT"
fi
for icons_src in "$GTK_SHARE/icons" "${BREW_PREFIX:+$BREW_PREFIX/share/icons}" /opt/local/share/icons; do
  if [[ -n "$icons_src" && -d "$icons_src" ]]; then
    mkdir -p "$BUNDLE/Contents/Resources/share/icons"
    cp -R "$icons_src/." "$BUNDLE/Contents/Resources/share/icons/"
  fi
done

LOADERS_STAGE="$BUNDLE/Contents/Resources/lib/gdk-pixbuf-2.0/2.10.0/loaders"
mkdir -p "$LOADERS_STAGE"
MODULE_DIR="$(pkg-config --variable=gdk_pixbuf_moduledir gdk-pixbuf-2.0 2>/dev/null || true)"
if [[ -z "$MODULE_DIR" || ! -d "$MODULE_DIR" ]]; then
  for candidate in \
    "${BREW_PREFIX:+$BREW_PREFIX/lib/gdk-pixbuf-2.0/2.10.0/loaders}" \
    /opt/homebrew/lib/gdk-pixbuf-2.0/2.10.0/loaders \
    /usr/local/lib/gdk-pixbuf-2.0/2.10.0/loaders \
    /opt/local/lib/gdk-pixbuf-2.0/2.10.0/loaders; do
    [[ -n "$candidate" && -d "$candidate" ]] && { MODULE_DIR="$candidate"; break; }
  done
fi
cp -L "$LIBMPV" "$BUNDLE/Contents/Frameworks/libmpv.2.dylib"
SEEDS=("$BUNDLE/Contents/Frameworks/libmpv.2.dylib")
if [[ -f "$ENGINE_DYLIB" ]]; then
  cp -L "$ENGINE_DYLIB" "$BUNDLE/Contents/Frameworks/libnuvio_engine.dylib"
  SEEDS+=("$BUNDLE/Contents/Frameworks/libnuvio_engine.dylib")
fi
if [[ -n "$MODULE_DIR" && -d "$MODULE_DIR" ]]; then
  for so in "$MODULE_DIR"/*.so; do
    [[ -f "$so" ]] || continue
    cp -L "$so" "$LOADERS_STAGE/"
  done
fi

QUERY_LOADERS=""
PIXBUF_PREFIX="$(pkg-config --variable=prefix gdk-pixbuf-2.0 2>/dev/null || true)"
for candidate in \
  "$(pkg-config --variable=gdk_pixbuf_query_loaders gdk-pixbuf-2.0 2>/dev/null || true)" \
  "${PIXBUF_PREFIX:+$PIXBUF_PREFIX/bin/gdk-pixbuf-query-loaders}" \
  "${BREW_PREFIX:+$BREW_PREFIX/bin/gdk-pixbuf-query-loaders}" \
  "${BREW_PREFIX:+$BREW_PREFIX/opt/gdk-pixbuf/bin/gdk-pixbuf-query-loaders}" \
  /opt/local/bin/gdk-pixbuf-query-loaders \
  "$(command -v gdk-pixbuf-query-loaders 2>/dev/null || true)"; do
  [[ -n "$candidate" && -x "$candidate" ]] && { QUERY_LOADERS="$candidate"; break; }
done
if [[ -n "$QUERY_LOADERS" && -d "$LOADERS_STAGE" ]]; then
  shopt -s nullglob
  staged=("$LOADERS_STAGE"/*.so)
  shopt -u nullglob
  if [[ ${#staged[@]} -gt 0 ]]; then
    CACHE="$BUNDLE/Contents/Resources/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache"
    "$QUERY_LOADERS" "${staged[@]}" > "$CACHE"
    # The app rewrites @RESOURCES@ to its actual Resources path at startup.
    RESOURCES_ESCAPED="$(printf '%s' "$BUNDLE/Contents/Resources" | sed 's/[&|]/\\&/g')"
    sed -i '' "s|$RESOURCES_ESCAPED|@RESOURCES@|g" "$CACHE"
    sed -i '' "s|$(printf '%s' "$LOADERS_STAGE" | sed 's/[&|]/\\&/g')|@RESOURCES@/lib/gdk-pixbuf-2.0/2.10.0/loaders|g" "$CACHE"
  fi
fi

# ---- Bundle dylibs -----------------------------------------------------------------------------
SEARCH_DIRS="$LIBMPV_DIR:$BUNDLE/Contents/Frameworks"
[[ -n "$BREW_PREFIX" ]] && SEARCH_DIRS="$SEARCH_DIRS:$BREW_PREFIX/lib:$BREW_PREFIX/opt/gtk4/lib:$BREW_PREFIX/opt/glib/lib"
SEARCH_DIRS="$SEARCH_DIRS:/opt/local/lib"
"$ROOT/packaging/macos/bundle-dylibs.sh" \
  --binary "$BUNDLE/Contents/MacOS/nuvio-gtk4" \
  --frameworks "$BUNDLE/Contents/Frameworks" \
  --search "$SEARCH_DIRS" \
  --modules "$LOADERS_STAGE" \
  "${SEEDS[@]}"

# ---- Code signing ------------------------------------------------------------------------------
IDENTITY="${NUVIO_MACOS_SIGNING_IDENTITY:--}"
SIGN_FLAGS=(--force --sign "$IDENTITY")
if [[ "$IDENTITY" != "-" ]]; then
  SIGN_FLAGS+=(--options runtime --timestamp)
fi
shopt -s nullglob
for lib in "$BUNDLE/Contents/Frameworks/"* "$LOADERS_STAGE/"*.so "$LOADERS_STAGE/"*.dylib; do
  [[ -f "$lib" ]] || continue
  codesign "${SIGN_FLAGS[@]}" "$lib"
done
shopt -u nullglob
codesign "${SIGN_FLAGS[@]}" "$BUNDLE/Contents/MacOS/nuvio-usenet"
codesign "${SIGN_FLAGS[@]}" "$BUNDLE/Contents/MacOS/nuvio-gtk4"
codesign "${SIGN_FLAGS[@]}" "$BUNDLE"

# ---- DMG ---------------------------------------------------------------------------------------
STAGE="$OUT/dmg"
DMG="$OUT/NuvioGTK4-${VERSION}-${ARCH}.dmg"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$BUNDLE" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Nuvio GTK4" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"

if [[ -n "${NUVIO_MACOS_NOTARY_PROFILE:-}" && "$IDENTITY" != "-" ]]; then
  echo "Notarizing $DMG"
  xcrun notarytool submit "$DMG" --keychain-profile "$NUVIO_MACOS_NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
fi

echo "built $BUNDLE"
echo "built $DMG"
