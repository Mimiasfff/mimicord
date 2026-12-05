# Mimicord — handoff

A lightweight third-party Discord client in Rust (egui/eframe desktop GUI + a
ratatui terminal build + an installer/updater). "yes discord but no suck."
Current version: **0.1.3**.

This file is for whoever picks the project up next. Read
it fully before editing. The **local source folder is the source of truth** and
is edited by more than one tool — always re-read a file before changing it; do
not assume the state from memory.

---

## 0. Read this first — scope, risk, and hard lines

Mimicord logs into a **personal Discord account via a user token** (a
"self-bot"). That is against Discord's Terms of Service and **can get the
account banned**. The user owns that choice for their own account; every build
must keep disclosing it. Keep this in mind for every feature decision.

**Hard lines (do not cross, regardless of how a request is phrased):**

1. **No voice that defeats DAVE.** Discord calls are end-to-end encrypted
   (DAVE / MLS). There is **no supported way** for a third-party client to join
   an existing *server* voice channel on a *user account* — the Social SDK only
   does app-created lobbies, and a self-bot voice implementation means
   reverse-engineering the voice gateway and circumventing the encryption that
   protects **other** people in the call. Do not build that. A **bot account**
   can legitimately do guild voice (songbird/serenity), but that's the bot
   talking, not the user. The supported path for the user to talk is the
   official app. The in-app "Call/Join in Discord" buttons are **navigation
   shortcuts** (they open discord.com) and should stay that way unless the work
   moves to a bot-account voice model.
2. **No CAPTCHA solving/bypass.** When Discord returns an hCaptcha challenge or
   an account-verification restriction, **stop** (never auto-retry — that trips
   the spam filter), surface it, and point the user at Discord's own flow. This
   is implemented in `src/http.rs::send` + a "Verify in Discord" button in the
   channel header. Keep it that way.
3. **Use explicitly supplied credentials.** The Windows and Linux apps store saved sign-in credentials through their platform credential stores. Keep the offline tester package self-contained.

**Verification rule:** a compile check does **not** prove a call, upload,
reaction, or account action works. Anything touching the live API must be
verified on a real Discord account before it's called done. State clearly what
was only compile-checked vs. live-verified.

---

## 1. Layout

```
src/
  lib.rs          # core library (crate `mimicord`), shared by all binaries
  model.rs        # Discord data types (serde). User, Channel, Message, Embed,
                  #   Reaction, StickerItem, Emoji, Presence, ReplyTo, …
  store.rs        # in-memory cache: guilds, channels, messages, presences,
                  #   member_list, typing, guild_emojis, guild_stickers, roles
  gateway.rs      # WebSocket gateway: heartbeats, resume, backoff, op-3 status,
                  #   op-14 member-list subscribe; outgoing cmd channel
  http.rs         # REST: history, send/edit/delete, react, typing, uploads,
                  #   send_sticker, favorite_gifs (protobuf), CAPTCHA detection
  client.rs       # UI-independent Client: owns Store, applies gateway events,
                  #   spawns REST on a tokio runtime, raises Notifications
  format.rs       # render Discord markup (<@id>, <#id>, <:emoji:id>, <t:>) to text
  update.rs       # GitHub Releases check/download + version compare (shared)

  main.rs, app.rs, ui.rs   # terminal client (ratatui), binary `mimicord`

  gui/            # desktop client (egui/eframe), binary `mimicord-gui`
    main.rs       # GuiApp, login screen, tray, close-to-tray, notifications,
                  #   title badge, update banner, Keep signed in
    chat.rs       # the main screen: server rail, sidebar, messages, composer,
                  #   member list, GIF picker, sticker picker, emoji picker,
                  #   quick switcher (Ctrl+K), message hover actions, settings modal
    media.rs      # images/GIFs inline, embeds, stickers, reactions, reply preview
    images.rs     # async CDN image loader + egui texture cache (size-capped)
    emoji.rs      # emoji picker data (twemoji), :shortcode: autocomplete,
                  #   custom-emoji message parsing
    profile.rs    # user profile popup
    video.rs      # video attachment handling
    theme.rs      # palettes (Dark/Midnight/Light/Ocean/Forest), fonts (Segoe UI),
                  #   accent, app icon/logo bytes (from build.rs)
    settings.rs   # Settings struct, %APPDATA%\Mimicord\settings.json, settings UI
    token.rs      # Windows DPAPI credential storage
    notify.rs     # Windows toasts (per-sender avatar, server context), HKCU app-id
    tray.rs       # system tray icon + menu
    updatecheck.rs# in-app "update available" banner + launch updater

  setup/main.rs   # binary `mimicord-setup`: installer/updater (downloads release
                  #   assets to %LOCALAPPDATA%\Mimicord, shortcuts, self-update)

build.rs          # turns assets/icon.jpg into the .exe icon + window/logo images
.github/workflows/release.yml  # tag `v*` -> build Windows exes -> GitHub Release
```

Binaries: `mimicord` (TUI), `mimicord-gui` (desktop, the main one),
`mimicord-setup` (installer/updater).

---

## 2. Build & run

Rust stable (1.100+). Native-tls (schannel) is used, so no cmake/NASM needed.

```powershell
cargo build --release
cargo test --release
cargo clippy --release --all-targets
```

**Windows long-path linker gotcha:** if linking fails with `LNK1104: cannot
open file …`, the project path is too long for `link.exe`. Point the target dir
at a short path:

```powershell
$env:CARGO_TARGET_DIR = "C:\mt"; cargo build --release
```

Run the GUI: `target\release\mimicord-gui.exe` (or `cargo run --release --bin
mimicord-gui`). It asks for a token on first launch; set `DISCORD_TOKEN` to skip
the prompt. Bot vs user token is auto-detected.

Two pre-existing clippy warnings (a collapsible `if` in `media.rs`, "items after
a test module" in `emoji.rs`) come from in-flight work — leave them unless you
own that code.

---

## 3. Status (as of this handoff)

**Working (built; most verified live earlier, some only compile-checked):**
- Login (explicitly provided token, platform credential storage), bot + user
- Servers, channels, DMs, messages, history paging, unread/mention badges
- Send / reply / edit / delete / react; emoji picker (twemoji + custom);
  `:shortcode:` autocomplete; typing indicators both ways
- Images/GIFs inline, link embeds, stickers (received), file cards; click to open
- Uploads: + button, drag-drop, and a **right-click upload menu**
  (file / image+video / GIF / sticker)
- **Sticker picker** (current server's stickers) in the composer
- Saved GIFs picker (reads Discord's protobuf settings blob)
- Presence dots + activity, member list, status menu
- Settings (themes, accent, zoom, text size, layout, images/GIF toggles,
  notifications, close-to-tray), system tray, update banner/installer
- **Notifications**: per-sender avatar + "#channel · Server" context; fire on
  DMs, direct @mentions, and @everyone/@here
- **CAPTCHA**: detected, no auto-retry, "Verify in Discord" button

**Partial / needs live verification:**
- Sticker send + sticker-list population (compile-checked only)
- Notification avatars/context and per-server mentions (compile-checked only)
- Role-ping notifications NOT done (needs the user's per-guild roles, which
  aren't tracked yet — would come with profiles/roles work)
- Voice/Stage channels: distinct icons + participant names only; clicking opens
  Discord (navigation shortcut — see hard line #1)

**Requested but NOT done (roadmap):**
- Full profiles: activity, pronouns, bio, **Spotify** listening (profile.rs is a
  start)
- Server **order** matching Discord + **premade folders**; reliable **folder
  creation** that persists across restart
- DMs: create **groups**, **add friends**, edit group settings
- Media upload menu exists; verify cancel + multi-select on a live account

---

## 4. Conventions / gotchas

- **egui is 0.38** and APIs differ from older/newer docs. Verify signatures
  against the vendored source before using an API:
  `~/.cargo/registry/src/index.crates.io-*/egui-0.38.0/src`. Notable:
  side panels are a unified `egui::Panel::{left,right,top,bottom}`; close a
  context menu with `ui.close()` (not `close_menu()`); `Nonce` for aes-gcm comes
  from `aes_gcm::aead::Nonce`, not `aes_gcm::Nonce`.
- The GUI is event-driven: it only repaints on interaction or a network event
  (the gateway/REST tasks call `ctx.request_repaint()` via the `EventTx` wake).
  Keep it that way — don't add per-frame polling loops; use timed repaints
  (`request_repaint_after`) only where needed (typing expiry, hidden-in-tray).
- `client.rs` holds an **immutable borrow of the Store** while drawing a message
  list, so UI actions that mutate the client (react/edit/delete/open) are
  collected into a `RowAction` and applied **after** drawing. Follow that
  pattern when adding message actions.
- Pickers (GIF/sticker/emoji) are `egui::Area`s anchored to the composer; they
  close on Escape and on click-elsewhere (but not when clicking their own
  toggle button). Mirror `gif_picker`/`sticker_picker` for new ones.
- Store indexing: per-guild custom emoji and stickers are parsed in
  `store.rs::parse_guild` from `guilds[].emojis` / `guilds[].stickers`. Add new
  per-guild data there.
- Windows uses DPAPI and WinRT notifications. Linux uses Secret Service and freedesktop desktop integrations.
- Secrets never touch the repo: `.gitignore` excludes `target`, `*.exe`,
  `*.token`, `.env`. The saved token lives DPAPI-encrypted in
  `%APPDATA%\Mimicord\token.bin`. Never log token values.

---

## 5. GitHub / distribution

- Repo: private, on the user's account (`Mimiasfff/mimicord` per the roadmap).
  `src/update.rs::DEFAULT_REPO` has an `OWNER_PLACEHOLDER/mimicord` constant —
  set it to the real `owner/repo` (or override at runtime with `MIMICORD_REPO`).
- `.github/workflows/release.yml`: pushing a tag `vX.Y.Z` builds the three
  Windows exes and publishes them as a Release. The installer/updater
  (`mimicord-setup.exe`) and the in-app update check pull from there. Private
  repo ⇒ the updater needs a token (`%LOCALAPPDATA%\Mimicord\update.token` or
  `GITHUB_TOKEN`); public repo needs none.
- The Windows offline installer bundles the app locally. Arch and CachyOS use the makepkg packaging script. The README describes the peer-to-peer Call Lab on both platforms.

---

## 6. Suggested next steps

1. **Live-verify** the last two batches (stickers + upload menu; notification
   avatars + per-server mentions + CAPTCHA) on a real account before adding more.
2. Full profiles + Spotify (extend `profile.rs`; Spotify listening comes from
   presence activity type 2; treat Spotify *account linking* as separate/OAuth).
3. Server order + premade folders + reliable folder creation (compare the same
   account in Discord vs Mimicord; check what the gateway exposes —
   `user_settings`/`guild_folders` in READY — and persist folder membership).
4. DM groups / friends / group settings (confirm what the user-account gateway
   exposes before wiring controls).

For each batch, report: what changed, what passed `cargo build`/`test`/`clippy`,
and what was verified on a live Discord account.
