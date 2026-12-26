#!/usr/bin/env bash
# Build a relocatable Linux x86_64 AppImage from the release binary.
#
# Usage:
#   tools/make_appimage.sh [path/to/linux-trainsim]
#
# Environment:
#   VERSION              release label (default: 0.1-alpha)
#   OUT_DIR              output folder (default: dist/)
#   CARGO_TARGET_DIR     used to find target/release/linux-trainsim
#   APPIMAGETOOL         path to appimagetool (otherwise PATH or downloaded)
#
# Layout in the AppDir:
#   AppRun
#   assets/              runtime fonts, sounds, map basemap and sample content
#   usr/bin/Open World Train Sim
#   usr/lib/             non-system shared libraries needed by the binary
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VERSION:-0.1-alpha}"
ARCH="${ARCH:-x86_64}"
APP_ID="open-world-train-sim"
BIN_NAME="Open World Train Sim"
DEFAULT_BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/linux-trainsim"
BIN="${1:-$DEFAULT_BIN}"
OUT_DIR="${OUT_DIR:-$ROOT/dist}"
OUT="$OUT_DIR/OpenWorldTrainSim-${VERSION}-${ARCH}.AppImage"
APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"

if [[ ! -x "$BIN" ]]; then
    printf 'make_appimage: release binary not found: %s\n' "$BIN" >&2
    printf 'Run: tools/proof_display.sh cargo build --release --offline\n' >&2
    exit 1
fi

TMP="$(mktemp -d /tmp/openworld-appimage-XXXXXX)"
cleanup() {
    rm -rf "$TMP"
}
trap cleanup EXIT

APPDIR="$TMP/OpenWorldTrainSim.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib"

# Binary and friendly aliases. The Spaced name is the actual executable.
install -m 0755 "$BIN" "$APPDIR/usr/bin/$BIN_NAME"
ln -sf "$BIN_NAME" "$APPDIR/usr/bin/OpenWorldTrainSim"
ln -sf "$BIN_NAME" "$APPDIR/usr/bin/$APP_ID"
strip --strip-unneeded "$APPDIR/usr/bin/$BIN_NAME" 2>/dev/null || true

# Runtime data. The game looks for assets/ in the working folder and two
# folders above the executable, which is AppDir/assets in this layout.
cp -a "$ROOT/assets" "$APPDIR/assets"

# Use the project icon if present; otherwise make a small fallback SVG.
ICON_SRC=""
for candidate in \
    "$ROOT/assets/open-world-train-sim.png" \
    "$ROOT/assets/icon.png" \
    "$ROOT/assets/openworldtrainsim.png" \
    "$ROOT/packaging/open-world-train-sim.png"; do
    if [[ -f "$candidate" ]]; then
        ICON_SRC="$candidate"
        break
    fi
done
if [[ -n "$ICON_SRC" ]]; then
    cp "$ICON_SRC" "$APPDIR/$APP_ID.png"
    ICON_FILE="$APP_ID"
else
    cat > "$APPDIR/$APP_ID.svg" <<'SVG'
<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
  <rect x="12" y="12" width="232" height="232" rx="44" fill="#123d57"/>
  <path d="M96 190 L72 244 M160 190 L184 244" stroke="#c8d3e0" stroke-width="7"/>
  <rect x="62" y="58" width="132" height="138" rx="22" fill="#e8a33a" stroke="#07141f" stroke-width="5"/>
  <rect x="80" y="82" width="40" height="44" rx="7" fill="#a9e8ff"/>
  <rect x="136" y="82" width="40" height="44" rx="7" fill="#a9e8ff"/>
  <rect x="68" y="168" width="120" height="16" rx="5" fill="#b32a26"/>
  <circle cx="88" cy="151" r="9" fill="#fff4c8"/>
  <circle cx="168" cy="151" r="9" fill="#fff4c8"/>
</svg>
SVG
    ICON_FILE="$APP_ID"
fi

cat > "$APPDIR/$APP_ID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Open World Train Sim
Comment=Drive real railway lines, OpenRails routes and trains
Exec=OpenWorldTrainSim
Icon=$ICON_FILE
Terminal=false
Categories=Game;Simulation;
StartupNotify=true
X-AppImage-Version=$VERSION
EOF

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
APPDIR="${APPDIR:-$HERE}"
export APPDIR
export LD_LIBRARY_PATH="$APPDIR/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export PATH="$APPDIR/usr/bin:$PATH"
cd "$APPDIR" || exit 1
exec "$APPDIR/usr/bin/Open World Train Sim" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

# Bundle shared libraries the binary needs, except the glibc baseline that
# must match the host. Resolve through ldd so this also works in a sysroot.
is_core_lib() {
    case "$1" in
        libc.so*|libm.so*|libpthread.so*|libdl.so*|librt.so*|libresolv.so*|\
        libutil.so*|libnsl.so*|libanl.so*|libmvec.so*|libBrokenLocale.so*|\
        libnss_*|libthread_db.so*|ld-linux*|linux-vdso*) return 0 ;;
        *) return 1 ;;
    esac
}
declare -A SEEN=()
queue=("$BIN")
while ((${#queue[@]} > 0)); do
    target="${queue[0]}"
    queue=("${queue[@]:1}")
    while IFS= read -r line; do
        soname=""
        path=""
        if [[ "$line" =~ ^[[:space:]]*([^[:space:]]+)[[:space:]]+=\>[[:space:]]+(/[^[:space:]]+) ]]; then
            soname="${BASH_REMATCH[1]}"
            path="${BASH_REMATCH[2]}"
        elif [[ "$line" =~ ^[[:space:]]*(/[^[:space:]]+) ]]; then
            soname="$(basename "${BASH_REMATCH[1]}")"
            path="${BASH_REMATCH[1]}"
        fi
        [[ -n "$soname" && -n "$path" && -f "$path" ]] || continue
        if is_core_lib "$soname"; then
            continue
        fi
        if [[ -n "${SEEN[$soname]:-}" ]]; then
            continue
        fi
        SEEN[$soname]=1
        cp -L "$path" "$APPDIR/usr/lib/$soname"
        queue+=("$path")
    done < <(ldd "$target" 2>/dev/null || true)
done

TOOL="${APPIMAGETOOL:-}"
if [[ -z "$TOOL" ]]; then
    if command -v appimagetool >/dev/null 2>&1; then
        TOOL="$(command -v appimagetool)"
    else
        TOOL="$TMP/appimagetool-x86_64.AppImage"
        printf 'make_appimage: downloading appimagetool...\n' >&2
        curl -fL --retry 3 --silent --show-error -o "$TOOL" "$APPIMAGETOOL_URL"
        chmod 0755 "$TOOL"
    fi
fi
if [[ ! -x "$TOOL" ]]; then
    printf 'make_appimage: appimagetool is not executable: %s\n' "$TOOL" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
rm -f "$OUT"
export ARCH
export APPIMAGE_EXTRACT_AND_RUN=1
"$TOOL" --no-appstream "$APPDIR" "$OUT"
printf 'make_appimage: wrote %s (%s)\n' "$OUT" "$(du -h "$OUT" | cut -f1)"
