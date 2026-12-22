#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SKIP_BUILD=0

for arg in "$@"; do
    case "$arg" in
        --skip-build) SKIP_BUILD=1 ;;
        -h|--help)
            echo "Usage: $0 [--skip-build]"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

VERSION="$(grep -m1 '^version' "$ROOT/crates/desktop/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
HOST_ARCH="$(uname -m)"
case "$HOST_ARCH" in
    x86_64) ARCH="amd64" ;;
    aarch64|arm64) ARCH="arm64" ;;
    *) ARCH="$(dpkg --print-architecture)" ;;
esac

BIN_SRC="$ROOT/target/release/speeto"
if [ "$SKIP_BUILD" -eq 0 ] || [ ! -x "$BIN_SRC" ]; then
    cargo build --locked --release -p speeto
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "Error: dpkg-deb is required to build .deb packages." >&2
    exit 1
fi

OUT_DIR="$ROOT/dist"
mkdir -p "$OUT_DIR"
OUT_DEB="$OUT_DIR/speeto_${VERSION}_${ARCH}.deb"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
chmod 0755 "$STAGE"

mkdir -p \
    "$STAGE/DEBIAN" \
    "$STAGE/usr/bin" \
    "$STAGE/usr/share/applications" \
    "$STAGE/usr/share/icons/hicolor/128x128/apps" \
    "$STAGE/usr/share/doc/speeto"

install -m 0755 "$BIN_SRC" "$STAGE/usr/bin/speeto"
if command -v strip >/dev/null 2>&1; then
    strip "$STAGE/usr/bin/speeto" || true
fi
install -m 0644 "$ROOT/packaging/linux/speeto.desktop" "$STAGE/usr/share/applications/speeto.desktop"
install -m 0644 "$ROOT/assets/icon.png" "$STAGE/usr/share/icons/hicolor/128x128/apps/speeto.png"
install -m 0644 "$ROOT/README.md" "$STAGE/usr/share/doc/speeto/README.md"

INSTALLED_SIZE="$(du -sk "$STAGE/usr" | awk '{print $1}')"

cat > "$STAGE/DEBIAN/control" <<EOF
Package: speeto
Version: $VERSION
Section: video
Priority: optional
Architecture: $ARCH
Installed-Size: $INSTALLED_SIZE
Maintainer: Speeto Maintainers <maintainers@speeto.local>
Depends: libc6, libgtk-3-0t64 | libgtk-3-0, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-libav, curl, python3
Recommends: ffmpeg, python3-venv
Description: Desktop app for localizing recorded lectures
 Speeto turns video or audio into synchronized subtitles, lets you review
 translations alongside the original recording, and manages FFmpeg, yt-dlp,
 Google Colab CLI, and Google Drive cache directly inside the app.
EOF
chmod 0644 "$STAGE/DEBIAN/control"

cat > "$STAGE/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "$STAGE/DEBIAN/postinst"

rm -f "$OUT_DEB"
dpkg-deb --root-owner-group --build "$STAGE" "$OUT_DEB"
echo "Built: $OUT_DEB"
dpkg-deb --info "$OUT_DEB"
