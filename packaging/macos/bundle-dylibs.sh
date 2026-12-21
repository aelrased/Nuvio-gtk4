#!/usr/bin/env bash
# Copies the non-system dylib closure of a macOS binary and optional seed dylibs into a
# Frameworks directory, rewrites install names to @rpath/<name> and adds the bundle rpath to the
# executable. Only runs on macOS (uses otool/install_name_tool).
#
# Usage:
#   bundle-dylibs.sh --binary <exe> --frameworks <dir> [--search <dir1:dir2>] [--modules <dir>] <seed.dylib>...
set -euo pipefail

BINARY=""
FRAMEWORKS=""
SEARCH=""
MODULES=""
SEEDS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary) BINARY="$2"; shift 2 ;;
    --frameworks) FRAMEWORKS="$2"; shift 2 ;;
    --search) SEARCH="$2"; shift 2 ;;
    --modules) MODULES="$2"; shift 2 ;;
    --) shift; SEEDS+=("$@"); break ;;
    -*) echo "bundle-dylibs: unknown option $1" >&2; exit 2 ;;
    *) SEEDS+=("$1"); shift ;;
  esac
done

[[ -n "$FRAMEWORKS" ]] || { echo "bundle-dylibs: --frameworks is required" >&2; exit 2; }
mkdir -p "$FRAMEWORKS"

is_system() {
  case "$1" in
    /System/Library/*|/usr/lib/*|/Library/Apple/*) return 0 ;;
    *) return 1 ;;
  esac
}

resolve_dep() {
  local dep="$1" name="$2" dir
  case "$dep" in
    @rpath/*|@loader_path/*)
      [[ -f "$FRAMEWORKS/$name" ]] && { echo "$FRAMEWORKS/$name"; return 0; }
      IFS=':' read -ra dirs <<< "$SEARCH"
      for dir in "${dirs[@]}"; do
        [[ -n "$dir" && -f "$dir/$name" ]] && { echo "$dir/$name"; return 0; }
      done
      local exe_dir=""
      [[ -n "$BINARY" ]] && exe_dir="$(dirname "$BINARY")"
      for dir in "$exe_dir" /opt/homebrew/lib /usr/local/lib; do
        [[ -n "$dir" && -f "$dir/$name" ]] && { echo "$dir/$name"; return 0; }
      done
      return 1
      ;;
    *)
      [[ -f "$dep" ]] && { echo "$dep"; return 0; }
      return 1
      ;;
  esac
}

# Copies one dylib into Frameworks and processes its own dependency closure.
bundle_library() {
  local file="$1"
  local name
  name="$(basename "$file")"
  local target="$FRAMEWORKS/$name"
  if [[ "$file" != "$target" && ! -f "$target" ]]; then
    cp -L "$file" "$target"
  fi
  chmod u+w "$target" 2>/dev/null || true
  if [[ ! -f "$target" ]]; then
    echo "bundle-dylibs: missing $file" >&2
    return 1
  fi
  # Avoid re-processing the same library repeatedly.
  case ":$PROCESSED:" in *":$name:"*) return 0 ;; esac
  PROCESSED="$PROCESSED:$name"
  install_name_tool -id "@rpath/$name" "$target" 2>/dev/null || true
  local deps dep dep_name src
  deps="$(otool -L "$target" | tail -n +2 | awk '{print $1}')"
  while IFS= read -r dep; do
    [[ -z "$dep" ]] && continue
    if is_system "$dep"; then continue; fi
    dep_name="$(basename "$dep")"
    if [[ "$dep" == "$name" ]]; then continue; fi
    if ! src="$(resolve_dep "$dep" "$dep_name")"; then
      echo "bundle-dylibs: cannot resolve $dep (needed by $name)" >&2
      return 1
    fi
    if [[ ! -f "$FRAMEWORKS/$dep_name" ]]; then
      bundle_library "$src"
    fi
    install_name_tool -change "$dep" "@rpath/$dep_name" "$target" 2>/dev/null || true
  done <<< "$deps"
}

# A loadable module (gdk-pixbuf loader) stays in its own directory; only its dependencies are
# copied into Frameworks and its references are rewritten to @rpath (resolved via the app rpath).
bundle_module() {
  local module="$1"
  chmod u+w "$module" 2>/dev/null || true
  local deps dep dep_name src
  deps="$(otool -L "$module" | tail -n +2 | awk '{print $1}')"
  while IFS= read -r dep; do
    [[ -z "$dep" ]] && continue
    if is_system "$dep"; then continue; fi
    dep_name="$(basename "$dep")"
    src="$(resolve_dep "$dep" "$dep_name")" || {
      echo "bundle-dylibs: cannot resolve $dep (needed by $(basename "$module"))" >&2
      exit 1
    }
    if [[ ! -f "$FRAMEWORKS/$dep_name" ]]; then
      bundle_library "$src"
    fi
    install_name_tool -change "$dep" "@rpath/$dep_name" "$module" 2>/dev/null || true
  done <<< "$deps"
}

PROCESSED=""
for seed in "${SEEDS[@]}"; do
  [[ -f "$seed" ]] || { echo "bundle-dylibs: seed not found: $seed" >&2; exit 1; }
  bundle_library "$seed"
done
if [[ -n "$MODULES" && -d "$MODULES" ]]; then
  shopt -s nullglob
  for module in "$MODULES"/*.so "$MODULES"/*.dylib; do
    [[ -f "$module" ]] && bundle_module "$module"
  done
  shopt -u nullglob
fi

if [[ -n "$BINARY" ]]; then
  chmod u+w "$BINARY" 2>/dev/null || true
  deps="$(otool -L "$BINARY" | tail -n +2 | awk '{print $1}')"
  while IFS= read -r dep; do
    [[ -z "$dep" ]] && continue
    if is_system "$dep"; then continue; fi
    dep_name="$(basename "$dep")"
    src="$(resolve_dep "$dep" "$dep_name")" || {
      echo "bundle-dylibs: cannot resolve $dep (needed by binary)" >&2
      exit 1
    }
    if [[ ! -f "$FRAMEWORKS/$dep_name" ]]; then
      bundle_library "$src"
    fi
    install_name_tool -change "$dep" "@rpath/$dep_name" "$BINARY" 2>/dev/null || true
  done <<< "$deps"
  # Idempotent: ignore "would duplicate path" when the rpath is already present.
  install_name_tool -add_rpath "@executable_path/../Frameworks" "$BINARY" 2>/dev/null || true
fi
