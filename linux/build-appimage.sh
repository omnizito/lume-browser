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
output=${1:-"$root/dist/Lume-Chromium-x86_64.AppImage"}

target=${CARGO_TARGET_DIR:-"$root/target"}/release
if [ "${LUME_ENGINE:-chromium}" = webkit ]; then
    cargo build --locked --release --no-default-features --features legacy-webkit -p lume-browser -p lume-web-extension
    install -Dm755 "$target/liblume_web_extension.so" "$appdir/usr/lib/lume/web-extensions/liblume_web_extension.so"
else
    cargo build --locked --release --features embedded-chromium --message-format=json-render-diagnostics >"$build/cargo.json"
    runtime=$(python3 - "$build/cargo.json" <<'PY'
import json
import sys
from pathlib import Path

with open(sys.argv[1]) as messages:
    for line in messages:
        message = json.loads(line)
        if message["reason"] == "build-script-executed" and "#cef-dll-sys@" in message["package_id"]:
            for entry in message["linked_paths"]:
                path = Path(entry.removeprefix("native="))
                if (path / "libcef.so").is_file():
                    print(path)
                    sys.exit(0)
raise SystemExit("Could not locate the Chromium runtime")
PY
    )
    mkdir -p "$appdir/usr/bin"
    for file in libcef.so libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json \
                v8_context_snapshot.bin icudtl.dat chrome_100_percent.pak chrome_200_percent.pak resources.pak; do
        cp "$runtime/$file" "$appdir/usr/bin/"
    done
    cp -R "$runtime/locales" "$appdir/usr/bin/"
    install -Dm644 "$runtime/CREDITS.html" "$appdir/usr/share/doc/lume/Chromium-CREDITS.html"
    install -Dm644 assets/CEF-LICENSE.txt "$appdir/usr/share/doc/lume/CEF-LICENSE.txt"
fi
install -Dm755 "$target/Lume" "$appdir/usr/bin/lume"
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
