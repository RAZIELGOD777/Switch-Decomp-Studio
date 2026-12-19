#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
runtime="${APPIMAGE_RUNTIME:-$HOME/.local/share/appimage-maker/runtime-x86_64}"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
root="$work/RomFS.AppDir"
mkdir -p "$root/usr/bin" dist
install -m 755 target/release/switch-decomp-studio "$root/usr/bin/romfs-extractor"
cp assets/switch-decomp-studio.png "$root/switch-romfs-extractor.png"
ln -s switch-romfs-extractor.png "$root/.DirIcon"
cat >"$root/switch-romfs-extractor.desktop" <<'DESKTOP'
[Desktop Entry]
Name=RomFS Extractor
Type=Application
Exec=AppRun %f
Icon=switch-romfs-extractor
Categories=Utility;Archiving;
Comment=Preview and extract plain Switch RomFS and homebrew NRO files
Terminal=false
StartupWMClass=switch-romfs-extractor
DESKTOP
cat > "$root/AppRun" <<'LAUNCH'
#!/bin/sh
set -eu
here=$(dirname "$(readlink -f "$0")")
case "${1:-}" in
  --romfs-info|--romfs-extract) exec "$here/usr/bin/romfs-extractor" "$@" ;;
  *) exec "$here/usr/bin/romfs-extractor" --romfs-extractor "$@" ;;
esac
LAUNCH
chmod +x "$root/AppRun"
mksquashfs "$root" "$work/image" -root-owned -noappend -comp zstd -quiet
cat "$runtime" "$work/image" > dist/RomFS-Extractor-x86_64.AppImage
chmod +x dist/RomFS-Extractor-x86_64.AppImage
