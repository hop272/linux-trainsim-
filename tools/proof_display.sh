#!/usr/bin/env bash
# Run a command with a headless proof display: Xvfb :99 plus software Vulkan
# (Mesa lavapipe). It needs no root, downloads only Ubuntu packages into a
# private temp root, and removes everything when the command exits.
#
# What is patched and why:
# - Xvfb, xkbcomp and libxkbcommon.so.0 have /usr/share/X11/xkb and /usr/bin
#   compiled in. They are copied to the temp root and those byte strings are
#   replaced with equal-length paths under the temp root, so xkbcomp and the
#   XKB data are found without root.
# - VK_ICD_FILENAMES points at a copy of lvp_icd.json whose library_path is
#   the temp root copy of libvulkan_lvp.so.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if ! command -v apt-get >/dev/null 2>&1 || ! command -v dpkg-deb >/dev/null 2>&1; then
    if [[ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]]; then
        printf 'proof display: using the active desktop; apt-get/dpkg-deb are unavailable\n' >&2
        exec "$@"
    fi
    printf 'proof display: apt-get/dpkg-deb or an active desktop is required\n' >&2
    exit 127
fi
ROOT="$(mktemp -d /tmp/linux-trainsim-display-XXXXXX)"
# Short per-run names: Xvfb and libxkbcommon carry the old paths as fixed
# 8-byte strings, so the replacement links must not be longer. They include
# the shell PID so two proof runs on one machine never collide in /tmp.
SUF="$(printf '%02x' $(( $$ % 256 )))"
# The Xvfb prefix replacement must stay 7 characters (8 with the slash) so
# it matches the old "/usr/bin" byte length exactly.
OW_LINK="/tmp/o$(printf '%x' $(( $$ % 16 )))"
OWX_LINK="/tmp/x$SUF"
DISP=":$(( 100 + $$ % 150 ))"
XVFB_PID=""
cleanup() {
    if [ -n "$XVFB_PID" ]; then kill "$XVFB_PID" 2>/dev/null || true; fi
    [ -L "$OW_LINK" ] && [ "$(readlink "$OW_LINK")" = "$ROOT/bin" ] && rm -f "$OW_LINK"
    [ -L "$OWX_LINK" ] && [ "$(readlink "$OWX_LINK")" = "$ROOT/sys/xkb" ] && rm -f "$OWX_LINK"
    rm -rf "$ROOT"
}
trap cleanup EXIT
mkdir -p "$ROOT/debs" "$ROOT/sys" "$ROOT/run" "$ROOT/bin" "$ROOT/lib" "$ROOT/apt/lists"
PKGS=(xvfb xserver-common xkb-data x11-xkb-utils libfontenc1 libxkbfile1 libxfont2
      libpixman-1-0 libunwind8 libgl1 libglx0 libglx-mesa0 libglvnd0 libglapi-mesa libegl1
      libfreetype6 libpng16-16t64 libxmuu1 libx11-6 libx11-xcb1 libxau6 libxdmcp6 libxcb1
      libxcb-glx0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-record0
      libxcb-render0 libxcb-shape0 libxcb-shm0 libxcb-xfixes0 libxcb-xinerama0 libxcb-xinput0
      libxcb-xkb1 libxcb-xrm0 libxcb-dri3-0 libxcb-present0 libxcb-sync1 libxshmfence1
      libxcursor1 libxrandr2 libxi6 libxinerama1 libxfixes3 libxrender1 libxext6
      libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libwayland-server0 libwayland-egl1
      libasound2t64 libgbm1 libdrm2 libbsd0 libmd0 libudev1 libffi8
      mesa-vulkan-drivers libvulkan1 libllvm20
      libasound2-dev libwayland-dev libudev-dev libxkbcommon-dev libx11-dev libxcb1-dev
      libxau-dev libxdmcp-dev libxcb-xkb-dev libxkbcommon-x11-dev libbsd-dev libmd-dev libffi-dev)
printf 'deb http://archive.ubuntu.com/ubuntu noble main universe\ndeb http://archive.ubuntu.com/ubuntu noble-updates main universe\n' > "$ROOT/apt/sources.list"
APT_OPTS=(-o "Dir::State::lists=$ROOT/apt/lists" -o "Dir::Etc::sourcelist=$ROOT/apt/sources.list" -o "Dir::Etc::sourceparts=-" -o "Debug::NoLocking=1")
if ! (cd "$ROOT/debs" && apt-get download "${APT_OPTS[@]}" "${PKGS[@]}" >/dev/null 2>&1); then
    apt-get update "${APT_OPTS[@]}" >/dev/null 2>&1
    (cd "$ROOT/debs" && apt-get download "${APT_OPTS[@]}" "${PKGS[@]}" >/dev/null 2>&1)
fi
for d in "$ROOT"/debs/*.deb; do dpkg-deb -x "$d" "$ROOT"; done
mkdir -p "$ROOT/sys"
ln -sfn "$ROOT/usr/share/X11/xkb" "$ROOT/sys/xkb"
# Short stable paths of at most 8 bytes for in-place binary string patches.
ln -sfn "$ROOT/bin" "$OW_LINK"
ln -sfn "$ROOT/sys/xkb" "$OWX_LINK"
python3 - "$ROOT" "$OW_LINK" "$OWX_LINK" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
ow_link = sys.argv[2]
owx_link = sys.argv[3]
old_xkb = b"/usr/share/X11/xkb"; new_xkb = owx_link.encode()
for name in ("Xvfb", "xkbcomp"):
    b = (root / "usr/bin" / name).read_bytes()
    b = b.replace(old_xkb, new_xkb + b"\0" * (len(old_xkb) - len(new_xkb)))
    if name == "Xvfb":
        b = b.replace(b"/usr/bin", (ow_link + "/").encode())
    p = root / "bin" / name; p.write_bytes(b); p.chmod(0o755)
for p in (root / "usr/lib/x86_64-linux-gnu").glob("libxkbcommon*.so*"):
    if p.is_symlink() or not p.is_file():
        continue
    b = p.read_bytes()
    if old_xkb in b:
        b = b.replace(old_xkb, new_xkb + b"\0" * (len(old_xkb) - len(new_xkb)))
        q = root / "lib" / p.name; q.write_bytes(b); q.chmod(0o755)
PY
# The Xvfb binary looks for xkbcomp in its compiled prefix; make both names.
ln -sfn "$ROOT/bin/xkbcomp" "$ROOT/xkbcomp"
ln -sfn "$(ls "$ROOT"/lib/libxkbcommon.so.0.* | head -1)" "$ROOT/lib/libxkbcommon.so.0" 2>/dev/null || true
sed "s#libvulkan_lvp.so#$ROOT/usr/lib/x86_64-linux-gnu/libvulkan_lvp.so#" \
    "$ROOT/usr/share/vulkan/icd.d/lvp_icd.json" > "$ROOT/lvp_icd.json"
export DISPLAY="$DISP"
export VK_ICD_FILENAMES="$ROOT/lvp_icd.json"
export VK_DRIVER_FILES="$ROOT/lvp_icd.json"
export WGPU_BACKEND=vulkan
export LD_LIBRARY_PATH="$ROOT/lib:$ROOT/usr/lib/x86_64-linux-gnu"
export PATH="$ROOT/bin:$ROOT/usr/bin:$PATH"
export XDG_RUNTIME_DIR="$ROOT/run"
export LIBGL_ALWAYS_SOFTWARE=1
export OW_PROOF_ROOT="$ROOT"
if [ -d "$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig" ]; then
    export PKG_CONFIG_PATH="$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig"
    export PKG_CONFIG_SYSROOT_DIR="$ROOT"
    export LIBRARY_PATH="$ROOT/usr/lib/x86_64-linux-gnu:$ROOT/usr/lib/x86_64-linux-gnu/pulseaudio"
    export CPATH="$ROOT/usr/include:$ROOT/usr/include/x86_64-linux-gnu"
fi
"$ROOT/bin/Xvfb" "$DISP" -screen 0 1280x720x24 -ac > "$ROOT/xvfb.log" 2>&1 &
XVFB_PID=$!
for _ in $(seq 1 50); do [ -S "/tmp/.X11-unix/X${DISP#:}" ] && break; sleep 0.1; done
"$@"
