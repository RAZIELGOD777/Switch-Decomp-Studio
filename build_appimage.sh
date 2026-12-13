#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_NAME="SwitchDecompStudio"
APP_ID="switch-decomp-studio"
BUILD_DIR="$ROOT_DIR/build_appimage"
APPDIR="$BUILD_DIR/${APP_NAME}.AppDir"
DIST_DIR="$ROOT_DIR/dist"
OUT_APPIMAGE="$DIST_DIR/${APP_NAME}-x86_64.AppImage"
BIN_PATH="$ROOT_DIR/target/release/switch-decomp-studio"

RUNTIME_BIN="${APPIMAGE_RUNTIME:-$HOME/.local/share/appimage-maker/runtime-x86_64}"
if [[ ! -f "$RUNTIME_BIN" ]]; then
    echo "ERROR: AppImage Type-2 runtime not found at $RUNTIME_BIN" >&2
    exit 1
fi
if [[ ! -f "$BIN_PATH" ]]; then
    echo "ERROR: Release binary not found at $BIN_PATH (run cargo build --release first)" >&2
    exit 1
fi

command -v mksquashfs >/dev/null 2>&1 || { echo "ERROR: mksquashfs is required." >&2; exit 1; }

echo "[1/4] Preparing clean AppDir..."
rm -rf "$BUILD_DIR"
mkdir -p "$APPDIR/usr/bin"
mkdir -p "$APPDIR/usr/share/icons/hicolor/256x256/apps"
mkdir -p "$DIST_DIR"

echo "[2/4] Copying native Rust binary & icon..."
cp "$BIN_PATH" "$APPDIR/usr/bin/switch-decomp-studio"
chmod +x "$APPDIR/usr/bin/switch-decomp-studio"
cp "$ROOT_DIR/assets/${APP_ID}.png" "$APPDIR/${APP_ID}.png"
cp "$ROOT_DIR/assets/${APP_ID}.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/${APP_ID}.png"
ln -sf "${APP_ID}.png" "$APPDIR/.DirIcon"

echo "[3/4] Writing .desktop entry and AppRun launcher..."
cat > "$APPDIR/${APP_ID}.desktop" << 'EOF'
[Desktop Entry]
Type=Application
Name=Switch Decomp Studio
GenericName=Nintendo Switch Ghidra Decompilation Studio
Comment=Decompile Nintendo Switch (AArch64) binaries to C with Ghidra (Native Rust)
Exec=AppRun %F
Icon=switch-decomp-studio
Categories=Development;Debugger;
Terminal=false
StartupNotify=true
EOF

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$APPDIR/${APP_ID}.desktop"
fi

cat > "$APPDIR/AppRun" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "${0}")")"
exec "$HERE/usr/bin/switch-decomp-studio" "$@"
EOF
chmod +x "$APPDIR/AppRun"

echo "[4/4] Building SquashFS image and assembling AppImage..."
SQUASHFS_IMG="$BUILD_DIR/${APP_NAME}.squashfs"
mksquashfs "$APPDIR" "$SQUASHFS_IMG" -root-owned -noappend -comp zstd -quiet

cat "$RUNTIME_BIN" "$SQUASHFS_IMG" > "$OUT_APPIMAGE"
chmod +x "$OUT_APPIMAGE"

ls -lh "$OUT_APPIMAGE"
echo "Successfully built native Rust AppImage: $OUT_APPIMAGE"
