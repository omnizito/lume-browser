#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
case "$(uname -sm)" in
    'Linux x86_64') ;;
    *) printf '%s\n' 'Packaging requires Linux x86-64.' >&2; exit 1 ;;
esac

tool=${APPIMAGETOOL:-appimagetool}
if ! command -v "$tool" >/dev/null 2>&1; then
    printf '%s\n' 'Set APPIMAGETOOL to the path to appimagetool.' >&2
    exit 1
fi

build=$(mktemp -d "${TMPDIR:-/tmp}/lume-appimage.XXXXXXXX")
trap 'rm -rf -- "$build"' EXIT HUP INT TERM
appdir="$build/Lume.AppDir"
output=${1:-"$root/dist/Lume-x86_64.AppImage"}

cargo build --locked --release -p lume-browser -p lume-web-extension
install -Dm755 target/release/Lume "$appdir/usr/bin/lume"
install -Dm755 target/release/liblume_web_extension.so "$appdir/usr/lib/lume/web-extensions/liblume_web_extension.so"
install -Dm755 linux/AppRun "$appdir/AppRun"
install -Dm644 linux/lume.desktop "$appdir/lume.desktop"
install -Dm644 linux/lume.desktop "$appdir/usr/share/applications/lume.desktop"
install -Dm644 README.md "$appdir/usr/share/doc/lume/README.md"
install -Dm644 THIRD_PARTY_NOTICES.md "$appdir/usr/share/doc/lume/THIRD_PARTY_NOTICES.md"
install -Dm644 assets/Lucide-LICENSE.txt "$appdir/usr/share/doc/lume/Lucide-LICENSE.txt"
mkdir -p "$appdir/usr/share/icons/hicolor/256x256/apps" "$(dirname -- "$output")"

python3 - "$appdir" <<'PY'
from pathlib import Path
import struct
import sys

appdir = Path(sys.argv[1])
icon = Path("assets/lume.ico").read_bytes()
_, _, entries = struct.unpack_from("<HHH", icon)
for i in range(entries):
    width, height, _, _, _, _, length, offset = struct.unpack_from("<BBBBHHII", icon, 6 + 16 * i)
    if (width, height) == (0, 0) and icon[offset:offset+8] == b"\x89PNG\r\n\x1a\n":
        png = icon[offset:offset+length]
        (appdir / "lume.png").write_bytes(png)
        (appdir / "usr/share/icons/hicolor/256x256/apps/lume.png").write_bytes(png)
        break
else:
    raise SystemExit("The 256 px Lume icon is missing")
PY

ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tool" "$appdir" "$output"
