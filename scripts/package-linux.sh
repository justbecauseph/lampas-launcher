#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

SKIP_BUILD=false
VERSION=""
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=true ;;
    *) VERSION="$arg" ;;
  esac
done

if [ -z "$VERSION" ]; then
  VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n1)"
  if [ -z "$VERSION" ]; then
    VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n1)"
  fi
fi
if [ -z "$VERSION" ]; then
  echo "Could not determine version from Cargo.toml" >&2
  exit 1
fi

if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Invalid version '$VERSION': expected MAJOR.MINOR.PATCH" >&2
  exit 1
fi

TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
if [ "$SKIP_BUILD" = "true" ] && [ -z "${CARGO_TARGET_DIR:-}" ] && [ ! -f "$TARGET_DIR/release/lampas-launcher-gpui" ] && [ -f "$REPO_ROOT/target-gpui/release/lampas-launcher-gpui" ]; then
  TARGET_DIR="$REPO_ROOT/target-gpui"
fi

if [ "$SKIP_BUILD" != "true" ]; then
  export CARGO_TARGET_DIR="$TARGET_DIR"
  cargo build --manifest-path "$REPO_ROOT/Cargo.toml" --locked --release -p lampas-launcher-gpui
fi

BIN="$TARGET_DIR/release/lampas-launcher-gpui"
if [ ! -f "$BIN" ]; then
  echo "Release binary not found at $BIN" >&2
  exit 1
fi

RELEASE_DIR="$REPO_ROOT/release"
STAGE_TAR="$RELEASE_DIR/stage-tar-$VERSION"
rm -rf "$STAGE_TAR"
mkdir -p "$STAGE_TAR/LampasLauncher-$VERSION/licenses" "$RELEASE_DIR"

cp "$BIN" "$STAGE_TAR/LampasLauncher-$VERSION/lampas-launcher"
chmod 0755 "$STAGE_TAR/LampasLauncher-$VERSION/lampas-launcher"
cp "$REPO_ROOT/assets/fonts/LICENSE.txt" "$STAGE_TAR/LampasLauncher-$VERSION/licenses/fonts-LICENSE.txt"

TAR_OUT="$RELEASE_DIR/LampasLauncher-$VERSION-Linux.tar.gz"
tar -C "$STAGE_TAR" -czf "$TAR_OUT" "LampasLauncher-$VERSION"
rm -rf "$STAGE_TAR"
echo "Linux tar.gz: $TAR_OUT"

# AppImage: relies on host libvulkan.so.1 & xdg-desktop-portal (no Mesa ICDs, no chrome-sandbox SUID)
if command -v appimagetool >/dev/null 2>&1; then
  APPDIR="$RELEASE_DIR/LampasLauncher.AppDir"
  rm -rf "$APPDIR"
  mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/licenses"
  cp "$BIN" "$APPDIR/usr/bin/lampas-launcher"
  chmod 0755 "$APPDIR/usr/bin/lampas-launcher"
  cp "$REPO_ROOT/assets/fonts/LICENSE.txt" "$APPDIR/usr/share/licenses/fonts-LICENSE.txt"
  cp "$REPO_ROOT/assets/lampas.png" "$APPDIR/lampas-launcher.png"
  cat > "$APPDIR/lampas-launcher.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Lampas Launcher
Exec=lampas-launcher
Icon=lampas-launcher
Categories=Game;
EOF
  cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/lampas-launcher" "$@"
EOF
  chmod 0755 "$APPDIR/AppRun"

  APPIMAGE_OUT="$RELEASE_DIR/LampasLauncher-$VERSION-Linux.AppImage"
  if [ "${CI:-}" = "true" ]; then
    ARCH=x86_64 appimagetool --appimage-extract-and-run "$APPDIR" "$APPIMAGE_OUT"
  else
    ARCH=x86_64 appimagetool "$APPDIR" "$APPIMAGE_OUT"
  fi
  rm -rf "$APPDIR"
  echo "Linux AppImage: $APPIMAGE_OUT"
elif [ "${CI:-}" = "true" ]; then
  echo "appimagetool not found on PATH in CI" >&2
  exit 1
else
  echo "appimagetool not found on PATH; skipping AppImage (tar.gz built)."
fi
