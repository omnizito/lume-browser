#!/bin/sh
set -eu

image=$(realpath "${1:-dist/Lume-Chromium-x86_64.AppImage}")
base=$(mktemp -d "${TMPDIR:-/tmp}/lume-smoke.XXXXXXXX")
server=
browser=
cleanup() {
    [ -z "$browser" ] || kill "$browser" 2>/dev/null || true
    [ -z "$server" ] || kill "$server" 2>/dev/null || true
    rm -rf -- "$base"
}
trap cleanup EXIT HUP INT TERM
export XDG_DATA_HOME="$base/data" XDG_CACHE_HOME="$base/cache" APPIMAGE_EXTRACT_AND_RUN=1
"$image" --version

python3 - "$base" >"$base/server.log" 2>&1 <<'PY' &
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

root = Path(sys.argv[1])
page = b'''<!doctype html><meta charset=utf-8><title>Lume smoke test</title>
<h1>Lume smoke test</h1><p>Rendering and request blocking in Lume.</p>
<script src=/content.js></script><script src=/ads/cbr.js></script>
<script>document.title = window.normal && !window.ad ? 'Lume Linux OK' : 'Lume Linux FAIL';</script>'''

class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        with (root / "requests").open("a") as log:
            print(self.path, file=log)
        if self.path == "/content.js":
            kind, body = "text/javascript", b"window.normal = true;"
        elif self.path == "/ads/cbr.js":
            kind, body = "text/javascript", b"window.ad = true;"
        else:
            kind, body = "text/html", page
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
(root / "port").write_text(str(server.server_port))
server.serve_forever()
PY
server=$!
for _ in $(seq 1 50); do [ ! -s "$base/port" ] || break; sleep .1; done
test -s "$base/port"
port=$(cat "$base/port")
"$image" "http://127.0.0.1:$port/" >"$base/lume.log" 2>&1 &
browser=$!

window=
for _ in $(seq 1 240); do
    window=$(xdotool search --onlyvisible --name 'Lume Linux OK' 2>/dev/null | head -n 1)
    [ -z "$window" ] || break
    sleep .5
done
if [ -z "$window" ]; then
    cat "$base/lume.log" "$base/server.log" >&2
    exit 1
fi
grep -qx /content.js "$base/requests"
! grep -qx /ads/cbr.js "$base/requests"
xdotool windowfocus --sync "$window" key ctrl+comma
for _ in $(seq 1 40); do
    if xdotool getwindowname "$window" | grep -q 'Settings'; then
        printf '%s\n' 'AppImage opened a page, ran the expected script, blocked the ad request, and opened Settings.'
        exit 0
    fi
    sleep .2
done
exit 1
