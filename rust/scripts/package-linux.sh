#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUST_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ELECTRON_REPO="${ELECTRON_REPO:-$RUST_ROOT/../../lampas-launcher}"

VERSION="${1:-}"
if [ -z "$VERSION" ]; then
  VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$RUST_ROOT/Cargo.toml" | head -n1)"
fi
if [ -z "$VERSION" ]; then
  echo "Could not determine version from rust/Cargo.toml" >&2
  exit 1
fi

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$RUST_ROOT/target-gpui}"
cargo build --manifest-path "$RUST_ROOT/Cargo.toml" --release -p lampas-launcher-gpui

BIN="$CARGO_TARGET_DIR/release/lampas-launcher-gpui"
if [ ! -f "$BIN" ]; then
  echo "Release binary not found at $BIN" >&2
  exit 1
fi

RELEASE_DIR="$RUST_ROOT/release"
STAGE_TAR="$RELEASE_DIR/stage-tar-$VERSION"
rm -rf "$STAGE_TAR"
mkdir -p "$STAGE_TAR/LampasLauncher-$VERSION/licenses" "$RELEASE_DIR"

cp "$BIN" "$STAGE_TAR/LampasLauncher-$VERSION/lampas-launcher"
chmod 0755 "$STAGE_TAR/LampasLauncher-$VERSION/lampas-launcher"
if [ -f "$ELECTRON_REPO/ui/assets/fonts/LICENSE.txt" ]; then
  cp "$ELECTRON_REPO/ui/assets/fonts/LICENSE.txt" "$STAGE_TAR/LampasLauncher-$VERSION/licenses/fonts-LICENSE.txt"
fi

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
  if [ -f "$ELECTRON_REPO/ui/assets/fonts/LICENSE.txt" ]; then
    cp "$ELECTRON_REPO/ui/assets/fonts/LICENSE.txt" "$APPDIR/usr/share/licenses/fonts-LICENSE.txt"
  fi
  if [ -f "$ELECTRON_REPO/assets/lampas.png" ]; then
    cp "$ELECTRON_REPO/assets/lampas.png" "$APPDIR/lampas-launcher.png"
  fi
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
  ARCH=x86_64 appimagetool "$APPDIR" "$APPIMAGE_OUT"
  rm -rf "$APPDIR"
  echo "Linux AppImage: $APPIMAGE_OUT"
else
  echo "appimagetool not found on PATH; skipping AppImage (tar.gz built)."
fi
