"""Run with xvfb-run -a python3 linux/smoke-session.py PATH_TO_APPIMAGE [--extensions]."""

import ctypes
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


class Site(http.server.BaseHTTPRequestHandler):
    visited = set()

    def do_GET(self):
        self.visited.add(self.path)
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(f"<title>Session test {self.path}</title>".encode())


def x(*args):
    return subprocess.check_output(["xdotool", *args], text=True).strip()


def wait_title(path):
    for _ in range(300):
        try:
            return x("search", "--onlyvisible", "--name", f"Session test /{path}.*Lume").splitlines()[0]
        except (subprocess.CalledProcessError, IndexError):
            time.sleep(0.1)
    raise AssertionError(f"Page {path} did not become active")


def close_window(window):
    # Xvfb has no window manager. Send WM_DELETE_WINDOW so GTK can save the session.
    lib = ctypes.CDLL("libX11.so.6")
    lib.XOpenDisplay.restype = ctypes.c_void_p
    display = ctypes.c_void_p(lib.XOpenDisplay(None))
    event = (ctypes.c_long * 24)()
    event[0] = 33  # ClientMessage
    event[3] = display.value
    event[4] = int(window)
    event[5] = lib.XInternAtom(display, b"WM_PROTOCOLS", 0)
    event[6] = 32
    event[7] = lib.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    lib.XSendEvent(display, int(window), 0, 0, ctypes.byref(event))
    lib.XCloseDisplay(display)


def test(root, base):
    profile = root / "lume"
    profile.mkdir()
    prefs = dict(restore_session=True, check_updates=False, https_only=True,
                 chrome_extensions="--extensions" in sys.argv)
    (profile / "preferences.json").write_text(json.dumps(prefs))
    session = profile / "session.json"
    tabs = [dict(url=base + "/one", title="One", pinned=True), dict(url=base + "/two", title="Two")]
    session.write_text(json.dumps(dict(windows=[dict(tabs=tabs, active=1)])))
    env = dict(os.environ, XDG_DATA_HOME=str(root), XDG_CACHE_HOME=str(root / "cache"),
               APPIMAGE_EXTRACT_AND_RUN="1")
    browser = subprocess.Popen([sys.argv[1]], env=env)
    try:
        window = wait_title("two")
        assert "/one" not in Site.visited
        x("windowfocus", "--sync", window)
        if prefs["chrome_extensions"]:
            x("key", "ctrl+t")
            time.sleep(0.3)
            x("key", "ctrl+l")
            x("type", "chrome://extensions")
            x("key", "Return")
            for _ in range(100):
                if "Extensions" in x("getwindowname", window):
                    break
                time.sleep(0.1)
            else:
                raise AssertionError("Extensions manager did not open")
            x("key", "ctrl+w")
            assert wait_title("two") == window
        x("key", "ctrl+shift+a")
        time.sleep(0.4)
        x("type", "one")
        time.sleep(0.3)
        x("key", "Return")
        assert wait_title("one") == window
        time.sleep(0.5)
        x("key", "ctrl+equal")
        time.sleep(0.4)
        assert json.loads((profile / "site-settings.json").read_text())["127.0.0.1"]["zoom"] > 0
        x("key", "ctrl+0", "ctrl+d")
        time.sleep(0.5)
        assert json.loads((profile / "recent-history.json").read_text())["bookmarks"][0]["url"] == base + "/one"
        close_window(window)
        assert browser.wait(20) == 0
        saved = json.loads(session.read_text())["windows"][0]
        assert saved["active"] == 0 and saved["tabs"][0]["pinned"]
        assert [t["url"] for t in saved["tabs"]] == [t["url"] for t in tabs]
        print("Lazy restore, tab search, zoom, bookmarks, shutdown and session save passed.")
    finally:
        if browser.poll() is None:
            browser.terminate()
            browser.wait(10)


if __name__ == "__main__":
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
            test(Path(directory), f"http://127.0.0.1:{server.server_port}")
