#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SKIP_BUILD=0
REQUIRE_TOOL=0

for arg in "$@"; do
    case "$arg" in
        --skip-build) SKIP_BUILD=1 ;;
        --require-tool) REQUIRE_TOOL=1 ;;
        -h|--help)
            echo "Usage: $0 [--skip-build] [--require-tool]"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

VERSION="$(grep -m1 '^version' "$ROOT/crates/desktop/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
ARCH="$(uname -m)"

BIN_SRC="$ROOT/target/release/speeto"
if [ "$SKIP_BUILD" -eq 0 ] || [ ! -x "$BIN_SRC" ]; then
    cargo build --locked --release -p speeto
fi

OUT_DIR="$ROOT/dist"
APPDIR="$OUT_DIR/Speeto.AppDir"
rm -rf "$APPDIR"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/128x128/apps"

install -m 0755 "$BIN_SRC" "$APPDIR/usr/bin/speeto"
if command -v strip >/dev/null 2>&1; then
    strip "$APPDIR/usr/bin/speeto" || true
fi
install -m 0644 "$ROOT/packaging/linux/speeto.desktop" "$APPDIR/usr/share/applications/speeto.desktop"
install -m 0644 "$ROOT/packaging/linux/speeto.desktop" "$APPDIR/speeto.desktop"
install -m 0644 "$ROOT/assets/icon.png" "$APPDIR/usr/share/icons/hicolor/128x128/apps/speeto.png"
install -m 0644 "$ROOT/assets/icon.png" "$APPDIR/speeto.png"
ln -sf speeto.png "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/speeto" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [ -n "$TOOL" ]; then
    OUT_APPIMAGE="$OUT_DIR/Speeto-${VERSION}-${ARCH}.AppImage"
    rm -f "$OUT_APPIMAGE"
    ARCH="$ARCH" "$TOOL" "$APPDIR" "$OUT_APPIMAGE"
    echo "Built: $OUT_APPIMAGE"
else
    echo "Prepared AppDir at: $APPDIR"
    echo "appimagetool not found in PATH; install appimagetool and run:"
    echo "  ARCH=$ARCH appimagetool \"$APPDIR\" \"$OUT_DIR/Speeto-${VERSION}-${ARCH}.AppImage\""
    if [ "$REQUIRE_TOOL" -eq 1 ]; then
        exit 1
    fi
fi
