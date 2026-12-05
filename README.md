# Mimicord

blahh discord bad. A lightweight Discord client written in Rust.

- **`mimicord-gui`**: the desktop app for Windows and Linux.
- **`mimicord`**: the terminal client. Windows adds the `.exe` extension to both names.

Both share one core (`src/lib.rs`), which only caches what you look at and only
redraws when something changes.

> **Warning:** logging in with your personal account through a third-party
> client breaks Discord's Terms of Service, and Discord can ban the account.
> You take that risk yourself. A bot token avoids it.

## Sign in

For a bot account you administer, create a bot in the Discord Developer Portal
and enter its token in Mimicord. Treat it like a password. Remembered credentials
are stored with Windows DPAPI or the Linux desktop keyring.


## Build on Windows

Install a current stable Rust toolchain and Visual Studio Build Tools with the Desktop development with C++ workload. Open PowerShell in the project folder and run:

```powershell
cargo build --locked --release --bins
```

The build produces `mimicord-gui.exe`, `mimicord.exe`, and `mimicord-setup.exe` in `target\release`. If the Windows linker reports `LNK1104` in a deeply nested project folder, set a shorter output path and retry:

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'Temp\mimicord-build'
cargo build --locked --release --bins
```

With that setting, the executables are under `$env:CARGO_TARGET_DIR\release`. The installer and updater fetch the app binaries from GitHub Releases and require a release with the expected assets. A private repository also requires GitHub read access.

### Offline Windows tester installer

Build the GUI with `cargo build --locked --release --bin mimicord-gui`, then
compile `packaging/windows/tester.iss` with Inno Setup. The installer bundles
`target/release/mimicord-gui.exe` and writes the setup EXE to `dist/windows/setup`.
Set `MIMICORD_TESTER_EXE` if your build uses a different path.

## Build on Arch Based Systems

The first Linux package targets x86-64 with KDE Plasma on Wayland. The same desktop binary
supports X11. From the project directory, build an installable package with:

```sh
sudo pacman -Syu --needed base-devel rust
bash ./build-linux.sh package
sudo pacman -U ./dist/linux/mimicord-*-x86_64.pkg.tar.zst
```

Run the package command as your regular user. It uses `makepkg` to build from
this checkout and prompts to install missing build and runtime dependencies.
After installation, look for **Mimicord** in the Plasma application launcher
or run `mimicord-gui` from a terminal.

For a build that runs directly from the source directory, install the system libraries and run:

```sh
sudo pacman -S --needed webkit2gtk-4.1 libappindicator libxkbcommon-x11 xdg-desktop-portal xdg-utils
bash ./build-linux.sh build
./target/release/mimicord-gui
```

This also builds the terminal client at `target/release/mimicord`. To run the source tests,
use `bash ./build-linux.sh test`. To update an installed package, rebuild and install
the new package with `pacman -U`.

- Plasma's file picker uses `xdg-desktop-portal-kde`.
- Desktop notifications use `libnotify`. Minimize-to-tray requires a desktop panel with a system tray.
- Video opens in a native WebKitGTK player window. `gst-plugins-good` and `gst-libav` add media codecs.
- Settings are saved in `${XDG_CONFIG_HOME:-$HOME/.config}/mimicord/settings.json`.
- Linux sign-in accepts an explicitly provided token. If the desktop provides a Secret Service
  keyring and `secret-tool` is installed, Mimicord can remember it.

## Code map

| File | What it does |
| --- | --- |
| `src/gateway.rs` | Live WebSocket connection: heartbeats, auto-resume, backoff, outgoing commands |
| `src/http.rs` | REST calls: history, sending, uploads, saved GIFs (with a small protobuf reader) |
| `src/store.rs` | In-memory cache: servers, channels, messages, presences, member list, reactions |
| `src/client.rs` | UI-independent client logic shared by both apps |
| `src/gui/` | Desktop app (egui): `chat.rs` screen, `media.rs` images/embeds/reactions, `images.rs` loader, `theme.rs`, `settings.rs`, `emoji.rs` picker, `token.rs` and `token_linux.rs` for platform login storage, `notify.rs` desktop notifications, `tray.rs` system tray |
| `src/main.rs`, `src/app.rs`, `src/ui.rs` | Terminal app (ratatui) |
