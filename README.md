# WhatsApp on Linux

A small, fast WhatsApp Web client for Linux, written in Rust. It uses the system
WebKitGTK engine, so it does not bundle Chromium.

- **Multiple accounts.** Each account runs in its own process and window, with its own login,
  data folder and dock icon (the app logo with the account's coloured initial).
- **Instant notifications.** Web notifications go straight to the desktop over D-Bus.
  Clicking one opens that chat.
- **Runs in the background.** Closing a WhatsApp window only hides it, so it stays connected
  and keeps notifying. The tray icon shows the total unread count.
- **Links open in your default browser.** Downloads go to `~/Downloads`, with a notification
  when each file is saved.

## Requirements

Rust (stable), plus the WebKitGTK 4.1 and AppIndicator development packages:

```sh
# Debian / Ubuntu
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev
# Fedora
sudo dnf install webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel
```

On GNOME, the tray icon needs the *AppIndicator and KStatusNotifierItem Support* extension.
Without it, everything still works: launch the app again to bring back the manager window.

## Install

```sh
./install.sh              # app menu entry + icon, in ~/.local
./install.sh --autostart  # also start hidden at login, so notifications work right away
./install.sh --uninstall  # remove the app; account data is kept
```

## Development

Debug builds are the **dev flavour**. They use separate config, data, socket and window
classes (`whatsapp-on-linux-dev`), so they never touch your real logins and can run next to
the installed app.

```sh
cargo run                          # dev manager
cargo run -- --account <id>        # one dev account window
cargo build --release --features dev   # optimised build, still on dev data
WOL_URL=http://127.0.0.1:8000/ cargo run -- --account <id>   # dev only: load a test page
cargo test
```

| | Prod (release) | Dev (debug or `--features dev`) |
|---|---|---|
| Accounts list | `~/.config/whatsapp-on-linux/accounts.json` | `~/.config/whatsapp-on-linux-dev/accounts.json` |
| Logins and cache | `~/.local/share/whatsapp-on-linux/accounts/<id>/` | `~/.local/share/whatsapp-on-linux-dev/accounts/<id>/` |

## How it works

- `whatsapp-on-linux` starts the **manager**: the account rail, the tray icon and one child
  process per account. A second launch only raises the running manager (via a Unix socket in
  `$XDG_RUNTIME_DIR`).
- `whatsapp-on-linux --account <id>` is one **account window**. The manager controls it over
  stdin (`focus`, `hide`, `reload`, `quit`) and reads its state and unread count from stdout.
  If the manager exits, its accounts exit with it.

## Notes

- This is an unofficial client for WhatsApp Web. It is not affiliated with WhatsApp or Meta.
  The app icon is an original design, not the WhatsApp logo.
- Voice and video calls are not available in WhatsApp Web, so they are not available here either.
