<p align="center">
  <img src="assets/lume.png" width="104" height="104" alt="Lume logo">
</p>

<h1 align="center">Lume</h1>

<p align="center">A native Rust browser for Windows and Linux with Brave's ad and tracker blocking engine.</p>

<p align="center">
  <a href="https://github.com/omnizito/lume-browser/releases">GitHub Releases</a>
</p>

## Download

| Platform | Release asset | Requirements |
| --- | --- | --- |
| Windows x64 | [Windows installer](https://github.com/omnizito/lume-browser/releases/latest/download/Lume-Windows-x64-Setup.exe) | Microsoft Edge WebView2 Evergreen Runtime |
| Linux x86-64 | [Linux AppImage](https://github.com/omnizito/lume-browser/releases/latest/download/Lume-x86_64.AppImage) | GTK 3 and WebKitGTK 4.1 |

### Windows

Run the setup file from Releases. It installs per user in `%LOCALAPPDATA%\Programs\Lume` without administrator privileges. It adds a Start menu shortcut and offers an optional desktop shortcut. The installer is unsigned.

Lume stores its settings and shortcuts in `%LOCALAPPDATA%\LumeBrowser` and WebView2 data in its `Profile` subfolder. Uninstalling preserves the profile and settings.

### Linux

Install the GTK 3 and WebKitGTK 4.1 runtime packages for your distribution. On Debian, the package names are `libgtk-3-0` and `libwebkit2gtk-4.1-0`.

```sh
chmod +x Lume-x86_64.AppImage
./Lume-x86_64.AppImage
```

On systems without FUSE, run `./Lume-x86_64.AppImage --appimage-extract-and-run`. Lume stores its profile and settings under `${XDG_DATA_HOME:-$HOME/.local/share}/lume`.

## Browser features

- **Search from the address bar.** Choose DuckDuckGo, Google, Brave Search, Bing, or Ecosia in Settings. DuckDuckGo is the default.
- **Import browser data.** In Settings, open **Import browser data** (under **Profiles** on Windows), pick a browser profile, and select what to import. Lume imports bookmarks and visited pages from Chromium browsers such as Helium, Chrome, Edge, and Brave, and from Firefox. It also imports Chromium's default search engine when Lume supports it. To use an exported bookmarks HTML file or a profile in a custom location, select that option in the browser list. Passwords are excluded.
- **Block ads and trackers.** Brave's `adblock-rust` engine uses bundled EasyList and EasyPrivacy rules. The toolbar shows blocked request counts and lets you toggle protection by tab.
- **Start browsing quickly.** Web views start when you navigate, so new tabs and Settings can open before the rendering engine starts.
- **Navigate with clear controls.** Lume uses Lucide vector icons, subtle tab and focus animations, toolbar hover shadows, and clickable tabs that reach the top edge of the Windows window.
- **Use keyboard shortcuts.** `Ctrl+L` selects the address bar, `Ctrl+T` opens a tab, `Ctrl+W` closes the current tab, and `Ctrl+,` opens Settings.

Both platforms offer private windows, layout and address bar preferences, session history, editable shortcuts, and site-specific cosmetic filtering. Windows uses WebView2 and can reduce memory in hidden tabs. Linux uses WebKitGTK and offers a smaller page cache through its memory setting. Lume's interface defaults to English on both platforms.

## Build from source

### Windows x64

Use stable Rust with the MSVC C++ build tools and Windows SDK. Install NSIS to build the installer.

```powershell
cargo test --locked
cargo build --release --locked
makensis /INPUTCHARSET UTF8 windows/lume.nsi
```

The installer is written to `dist/Lume-Windows-x64-Setup.exe`.

### Linux x86-64

Use stable Rust, a C toolchain, `pkg-config`, Python 3, the GTK 3, WebKitGTK 4.1, and SQLite 3 development packages, and `appimagetool`.

```sh
APPIMAGETOOL=/path/to/appimagetool sh linux/build-appimage.sh
```

The package is written to `dist/Lume-x86_64.AppImage`. The [Linux smoke test](linux/smoke-appimage.sh) starts the AppImage with an isolated profile, opens Settings, and checks that an ad request never reaches a local test server.

## Credits

Lume's desktop design draws inspiration from [Helium](https://github.com/imputnet/helium-windows). See the [third-party notices](THIRD_PARTY_NOTICES.md) for Brave's blocking engine, EasyList, EasyPrivacy, Inter, and Lucide.
