# Mimicord

blahh discord bad. A lightweight Discord client written in Rust.

- **`mimicord-gui`**: the desktop app for Windows and Linux.
- **`mimicord`**: the terminal client. Windows adds the `.exe` extension to both names.

Both share one core (`src/lib.rs`), which only caches what you look at and only
redraws when something changes.

> **Warning:** logging in with your personal account through a third-party
> client breaks Discord's Terms of Service, and Discord can ban the account.
> You take that risk yourself. A bot token avoids it.

Follow the [Mimicord roadmap](https://github.com/Mimiasfff/mimicord/issues/7) for desktop changes and testing status.

## Sign in

For a bot account you administer, create a bot in the Discord Developer Portal
and enter its token in Mimicord. Treat it like a password. Remembered credentials
are stored with Windows DPAPI or the Linux desktop keyring.


## Call Lab

Open **Call Lab** from the login screen or a chat header. On Windows, **Minimize** keeps the embedded call running while you switch chats.
**Show call** restores the controls and screen preview. On Linux, the call opens
in a separate Chromium app window.
You can also run Mimicord with `--call-lab` to open it directly. Both people
need the Call Lab build. Internet calls use direct WebRTC when the networks allow it.

1. Create an invite and send the code privately to the other tester.
2. The other tester pastes it into **Code from your peer**, clicks
   **Connect**, then sends the generated answer back.
3. Paste the answer and click **Connect**. Enable your microphone
   or choose a screen or window to share after connecting. A screen preview
   made before connecting stays local until you click **Share preview**.
4. To share sound, turn on **Share screen audio** before opening the picker.
   Choose a source that offers **Share audio** and enable it in the picker.
   Both testers need the same Call Lab build. Audio depends on the selected
   source and the system screen picker.
5. Click **End call** to stop the local microphone and screen capture.

The prototype uses WebRTC with manually exchanged invite and answer codes. Discord
voice channels and DM calls still open in Discord.

Under **Network settings**, use **Internet (direct)** for normal calls. It asks
Google's public STUN service to discover a direct route. If the networks block
direct calls, select **TURN relay** and enter the address and credentials from
your relay provider. Use a TCP/TLS URL such as
`turns:relay.example.com:443?transport=tcp` if your provider offers one.
Set the mode before making a fresh invite. The invite contains connection
candidates and session keys. TURN credentials stay in the call window and
are kept out of the invite. Send invite and answer codes privately.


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

### Offline Windows installer

Each release includes `Mimicord-<version>-Setup.exe`, which installs without
downloading anything. It installs into the same folder as `mimicord-setup.exe`
(`%LOCALAPPDATA%\Mimicord`), with the desktop app, the terminal client and the
updater, so **Settings → Updates** keeps working afterwards.

To build it yourself, run `cargo build --locked --release --bins`, then compile
`packaging/windows/setup.iss` with Inno Setup 6
(`ISCC.exe /DAppVersion=0.1.10 packaging\windows\setup.iss`). The setup EXE is
written to `dist/windows/setup`. Set `MIMICORD_BIN_DIR` if the `.exe` files
aren't in `target\release`.

## Build on Arch Based Systems

The Linux package targets x86-64 Arch and CachyOS with KDE Plasma on Wayland. The same desktop binary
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
sudo pacman -S --needed webkit2gtk-4.1 libappindicator libxkbcommon-x11 xdg-desktop-portal xdg-utils chromium
bash ./build-linux.sh build
./target/release/mimicord-gui
```

This also builds the terminal client at `target/release/mimicord`. To run the source tests,
use `bash ./build-linux.sh test`. To update an installed package, rebuild and install
the new package with `pacman -U`.

- Plasma's file picker and Wayland screen picker use `xdg-desktop-portal-kde`.
- Open **Call Lab** from chat or sign-in for voice and screen sharing in a separate Chromium app window.
  Mimicord's main window remains native.
  Windows and Linux peers use the same invite codes. Screen audio depends on the capture source
  and desktop support. With PipeWire, use `pipewire-pulse` for microphone and playback.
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
