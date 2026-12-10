<p align="center"><img src="assets/parley.svg" width="112" alt="Parley logo"></p>

<h1 align="center">Parley</h1>

<p align="center">
  <a href="https://github.com/aiyu-ayaan/Parley/releases"><img src="https://img.shields.io/github/v/release/aiyu-ayaan/Parley?include_prereleases&label=release" alt="Latest release"></a>
  <a href="https://github.com/aiyu-ayaan/Parley/actions/workflows/release.yml"><img src="https://github.com/aiyu-ayaan/Parley/actions/workflows/release.yml/badge.svg" alt="Release workflow"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT License"></a>
</p>

A small WhatsApp Web client for Linux, written in Rust. Each account runs in the Chrome
(or Chromium, Brave, Edge) already on your system, so voice and video calls work. Parley does
not bundle a browser.

- **Multiple accounts.** Each account runs in its own Chrome app window with its own profile,
  login and dock entry. One QR scan per account covers chats and calls.
- **Voice and video calls.** Microphone, camera and screen sharing are granted up front.
- **Notifications.** Chrome shows them on the desktop. Clicking one opens that chat.
- **Runs in the background.** Closing a WhatsApp window keeps the account running minimized,
  so it stays connected and keeps notifying. The tray icon shows the total unread count.
- **Links open in your default browser.** Downloads go to `~/Downloads`, with a notification
  when each file is saved.

## Install

One command, no root needed for the app itself (x86_64):

```sh
curl -fsSL https://raw.githubusercontent.com/aiyu-ayaan/Parley/master/install.sh | sh
```

It installs WebKitGTK 4.1, AppIndicator and libxdo with your package manager (apt, dnf, pacman or
zypper; `sudo` asks for your password) when they are missing, then the newest release into
`~/.local`, with an app menu entry and icons. Running it again updates Parley; a failed update
leaves the installed version untouched.

It takes the newest **stable** release. While there is none, it falls back to the newest
**beta**, then the newest **alpha**.

```sh
... | sh -s -- --channel beta    # start from beta (falls back to alpha)
... | sh -s -- --version 0.0.1   # one exact release
... | sh -s -- --autostart       # also start hidden at login, so notifications work right away
... | sh -s -- --uninstall       # remove the app; account data is kept
./install.sh --from-source       # build and install this checkout instead (needs Rust)
```

On GNOME, the tray icon needs the *AppIndicator and KStatusNotifierItem Support* extension.
Without it, everything still works: launch the app again to bring back the manager window.

## Building from source

Rust (stable), plus the WebKitGTK 4.1, AppIndicator and libxdo development packages
(`./install.sh --from-source` installs these for you):

```sh
# Debian / Ubuntu
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev
# Fedora
sudo dnf install webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel libxdo-devel
```

## Releasing

A marker at the start of a commit subject on `master` asks for a release
([`.github/workflows/release.yml`](.github/workflows/release.yml)):

| Marker | Example |
|---|---|
| `!alpha` | nothing released → `0.0.1-alpha.1`, then `0.0.1-alpha.2` |
| `!beta` | `0.0.1-alpha.3` → `0.0.1-beta.1` |
| `!stable` | `0.0.1-beta.2` → `0.0.1` |
| `!fix` / `!feat` / `!major` | `1.4.2` → `1.4.3` / `1.5.0` / `2.0.0` |
| `!patch` | rebuild the released version in place |

The marker opens a release PR (version bump and CHANGELOG entry). **Merging that PR releases**:
the Linux x86_64 tarball is built and published as a GitHub Release, which the installer picks up.

## Development

Debug builds are the **dev flavour**. They use separate config, data, socket and window
classes (`parley-dev`), so they never touch your real logins and can run next to
the installed app.

```sh
cargo run                          # dev manager
cargo run -- --account <id>        # one dev account window
cargo build --release --features dev   # optimised build, still on dev data
PARLEY_URL=http://127.0.0.1:8000/ cargo run -- --account <id>   # dev only: load a test page
cargo test
```

| | Prod (release) | Dev (debug or `--features dev`) |
|---|---|---|
| Accounts list | `~/.config/parley/accounts.json` | `~/.config/parley-dev/accounts.json` |
| Logins and cache | `~/.local/share/parley/accounts/<id>/` | `~/.local/share/parley-dev/accounts/<id>/` |

## How it works

- `parley` starts the **manager**: the account rail, the tray icon and one child
  process per account. A second launch only raises the running manager (via a Unix socket in
  `$XDG_RUNTIME_DIR`).
- `parley --account <id>` is one **account window**. The manager controls it over
  stdin (`focus`, `hide`, `reload`, `quit`) and reads its state and unread count from stdout.
  If the manager exits, its accounts exit with it.

## Notes

- This is an unofficial client for WhatsApp Web. It is not affiliated with WhatsApp or Meta.
  WhatsApp is a trademark of WhatsApp LLC. The Parley logo is an original design, not the
  WhatsApp logo.
- **Needs Chrome, Chromium, Brave or Edge.** Parley tries them in that order; set
  `PARLEY_BROWSER` to pick one. The system WebKitGTK cannot place calls (Ubuntu and Arch
  build it without WebRTC), so accounts run in Chrome. WebKitGTK still draws the manager.
  The snap of Chromium cannot use Parley's profile folder: use Chrome or a non-snap build.
- **About 550 MB of memory for one running account** (measured, window hidden), most of
  it WhatsApp Web itself. Each further account adds about as much. The manager window
  frees its page when closed. Stop accounts you don't need from the manager.
- **Closing a window reloads WhatsApp** in the background (a few seconds), because Chrome
  exits with its last window.
- **Accounts added before this version** use a new profile: scan the QR code once more.

## License

Parley is released under the [MIT License](LICENSE). Its Rust dependencies keep their own
licenses; `cargo tree` lists them. WebKitGTK and the other system libraries it links are
installed from your distribution under their own licenses.
