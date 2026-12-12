<p align="center">
  <img src="assets/lume.png" width="104" height="104" alt="Lume logo">
</p>

<h1 align="center">Lume</h1>

<p align="center">A native Rust browser for Windows and Linux with Brave's ad and tracker blocking engine.</p>

<p align="center">
  <a href="https://github.com/omnizito/lume-browser/releases">GitHub Releases</a>
</p>

## Download

Both downloads include the Chromium engine.

| Platform | Release asset | Requirements |
| --- | --- | --- |
| Windows x64 | [Windows installer](https://github.com/omnizito/lume-browser/releases/latest/download/Lume-Windows-x64-Setup.exe) | 64-bit Windows |
| Linux x86-64 | [Linux AppImage](https://github.com/omnizito/lume-browser/releases/latest/download/Lume-x86_64.AppImage) | GTK 3, Chromium system libraries, X11 or XWayland, and unprivileged user namespaces |

### Windows

Run the setup file from Releases. It installs per user in `%LOCALAPPDATA%\Programs\LumeChromium` without administrator privileges. It adds a Start menu shortcut and offers an optional desktop shortcut. The installer is unsigned.

Lume stores its settings, shortcuts, and Chromium profile in `%LOCALAPPDATA%\LumeBrowser`. Uninstalling preserves the profile and settings.

### Linux

Use an X11 or XWayland session. The Chromium sandbox uses unprivileged user namespaces.

```sh
chmod +x Lume-x86_64.AppImage
./Lume-x86_64.AppImage
```

On systems without FUSE, run `./Lume-x86_64.AppImage --appimage-extract-and-run`. Lume stores its profile and settings under `${XDG_DATA_HOME:-$HOME/.local/share}/lume`.

### Linux Chromium features in this source tree

- Press **Ctrl+Shift+A** or type `@tabs ` to search open tabs and saved workspaces. Right-click a tab to pin or mute it. **Ctrl+Shift+T** reopens a closed page.
- In **Settings**, enable session restore to reopen the last window. Background tabs load on selection. Optional suspension skips pinned, playing, muted, split and excluded tabs after 30 minutes of inactivity.
- Use **Ctrl+D** to bookmark a page and **Ctrl+Shift+O** to edit names, addresses and folders. Optional folder sync shares readable JSON files containing bookmarks and browsing history. Choose a trusted folder.
- The shield shows cookie counts, site data controls, zoom reset and exceptions. Settings include HTTPS upgrades, clearing data on exit and site permissions. **Ctrl+0** resets zoom.
- The menu includes Reader mode, Picture in Picture and developer tools (**F12**). Chrome extensions are experimental and require a restart after enabling them. Update checks open GitHub releases for manual installation.
- Password saving and HTTPS autofill require `/usr/bin/secret-tool` (Debian package `libsecret-tools`), GNU `timeout` and an unlocked Secret Service keyring in the desktop session. The profile stores site names, usernames and keyring references. Passwords stay out of folder sync.

## Browser features

- **Search from the address bar.** Choose DuckDuckGo, Google, Brave Search, Bing, or Ecosia in Settings. DuckDuckGo is the default.
- **Get address suggestions as you type.** Find recent pages, imported history, bookmarks, and shortcuts. When Lume completes a known address, it selects the added text. Keep typing to replace it, press Tab to accept it, or press Escape to dismiss it. Suggestions are generated locally.
- **Import browser data.** In Settings, open **Import browser data** (under **Profiles** on Windows), pick a browser profile, and select what to import. Lume imports bookmarks and visited pages from Chromium browsers such as Helium, Chrome, Edge, and Brave, and from Firefox. It also imports Chromium's default search engine when Lume supports it. To use an exported bookmarks HTML file or a profile in a custom location, select that option in the browser list. Passwords are excluded.
- **Block ads and trackers.** Brave's `adblock-rust` engine uses bundled EasyList and EasyPrivacy rules. The toolbar shows blocked request counts and lets you toggle protection by tab.
- **Start browsing quickly.** Lume creates a web view when you first navigate in a tab.
- **Save workspaces.** Keep named sets of tabs and split views. Restored tabs load as you select them.
- **Arrange tabs by dragging.** Reorder tabs, move them between Lume windows, or drop one outside the window to detach it. Drop a tab on the right side of a page to enter split view.
- **Inspect memory use.** Open **Memory panel** in the browser menu (under **More tools** on Windows). View resident process memory, compare JavaScript heap estimates, and suspend background tabs until you select them again.
- **Navigate with clear controls.** Lume uses Lucide vector icons, subtle tab and focus animations, toolbar hover shadows, and clickable tabs that reach the top edge of the Windows window.
- **Use keyboard shortcuts.** `Ctrl+L` selects the address bar, `Ctrl+T` opens a tab, `Ctrl+W` closes the current tab, and `Ctrl+,` opens Settings.

Both platforms offer private windows, layout and address bar preferences, session history, editable shortcuts, and site-specific cosmetic filtering. Lume defaults to bundled Chromium and an English interface on both platforms.

## Build from source

### Bundled Chromium

The Chromium builds ship Chromium Embedded Framework (CEF) with Lume and use Brave's ad-blocking engine. Lume keeps its bookmarks, history, shortcuts, and preferences in their existing locations. Chromium uses a new profile for cookies, site data, and cache.

On Windows x64, install the MSVC C++ build tools, Windows SDK, CMake, and Ninja. Run the following to build a standalone folder. Add `-MakeNsis makensis` to produce the installer.

```powershell
& .\windows\build-chromium.ps1
```

On Linux x86-64, install the GTK 3, X11, and SQLite 3 development packages, Python 3, and AppImage tooling. The AppImage uses X11 or XWayland and Chromium's Linux namespace sandbox. The user account needs permission to create user namespaces.

```sh
APPIMAGETOOL=/path/to/appimagetool sh linux/build-appimage.sh
```

The build produces `dist/Lume-Chromium-x86_64.AppImage`. Cargo downloads the matching CEF runtime on the first build.

### Legacy Windows build

Use stable Rust with the MSVC C++ build tools and Windows SDK. Install NSIS to build the installer.

```powershell
cargo test --locked --no-default-features --features legacy-webview2
cargo build --release --locked --no-default-features --features legacy-webview2
makensis /INPUTCHARSET UTF8 windows/lume.nsi
```

The installer is written to `dist/Lume-Windows-x64-Setup.exe`.

### Legacy Linux build

Use stable Rust, a C toolchain, `pkg-config`, Python 3, the GTK 3, WebKitGTK 4.1, and SQLite 3 development packages, and `appimagetool`.

```sh
LUME_ENGINE=webkit APPIMAGETOOL=/path/to/appimagetool sh linux/build-appimage.sh dist/Lume-x86_64.AppImage
```

The package is written to `dist/Lume-x86_64.AppImage`. The [Linux smoke test](linux/smoke-appimage.sh) starts the AppImage with an isolated profile, opens Settings, and checks that an ad request never reaches a local test server.

## Credits

Lume's desktop design draws inspiration from [Helium](https://github.com/imputnet/helium-windows). See the [third-party notices](THIRD_PARTY_NOTICES.md) for Brave's blocking engine, EasyList, EasyPrivacy, Inter, and Lucide.
