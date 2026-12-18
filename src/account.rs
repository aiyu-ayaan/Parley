//! One WhatsApp account: a Chrome app window with its own profile, driven over the DevTools
//! protocol on a private pipe (fds 3 and 4; no network port).
//!
//! Chrome, not the system WebKitGTK: WhatsApp Web calls need WebRTC, which the WebKitGTK of
//! Ubuntu and Arch is built without. One profile per account, so chats and calls share one login.
//!
//! The manager talks to it over a line protocol:
//! stdin  <- `focus` | `hide` | `reload` | `quit`
//! stdout -> `state open` | `state background` | `unread <n>`
use crate::{config, icon};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};

const URL: &str = "https://web.whatsapp.com/";
/// Reports the page title to Parley. Target title events lag by seconds, this does not.
const BINDING: &str = "__parleyTitle";
const TITLE_JS: &str = "(() => { let t; setInterval(() => { if (document.title !== t) { t = document.title; \
    window.__parleyTitle?.(t); } }, 1000); })()";

/// Chromium-family browsers, tried in order. Chrome first: Ubuntu's `chromium` is a snap,
/// which cannot use a profile under the hidden ~/.local/share. `PARLEY_BROWSER` goes first.
const BROWSERS: &[&str] =
    &["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "brave-browser", "microsoft-edge-stable"];

const FLAGS: &[&str] = &[
    "--remote-debugging-pipe",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--disable-extensions",
    "--disable-component-extensions-with-background-pages",
    "--disable-default-apps",
    "--disable-component-update",
    "--disable-background-networking",
    "--renderer-process-limit=1",
    // Memory: no spare renderer kept warm; audio and network services run in the browser
    // process instead of a process each; V8 favours size over speed. No --in-process-gpu: a GPU
    // failure (Ubuntu 26.10 + hybrid NVIDIA, dmabuf import) then kills the whole browser.
    "--disable-features=Translate,OptimizationHints,MediaRouter,SpareRendererForSitePerProcess,AudioServiceOutOfProcess",
    "--enable-features=NetworkServiceInProcess2",
    "--js-flags=--optimize-for-size",
    // A minimized window is otherwise throttled, which delays messages and notifications.
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

enum Ev {
    Cmd(String),
    StdinEof,
    Cdp(Value),
    /// Chrome closed its end of the pipe: it exited. Carries the launch number.
    CdpEof(u32),
    /// Time to give memory back, if the window is hidden.
    Trim,
}

enum Pending {
    Attach,
    Window,
}

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("")
}

fn is_whatsapp(url: &str) -> bool {
    let h = host(url);
    ["whatsapp.com", "whatsapp.net"].iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

fn is_external_scheme(url: &str) -> bool {
    ["http://", "https://", "mailto:", "tel:"].iter().any(|s| url.starts_with(s))
}

/// Links open in the user's default browser. `blob:`/`data:` never leave the app.
fn open_external(url: &str) {
    if is_external_scheme(url) {
        if let Err(e) = open::that_detached(url) {
            eprintln!("open {url}: {e}");
        }
    }
}

/// WhatsApp puts the unread count in the title: "(3) WhatsApp".
fn unread_from_title(t: &str) -> u32 {
    t.strip_prefix('(').and_then(|r| r.split_once(')')).and_then(|(n, _)| n.trim().parse().ok()).unwrap_or(0)
}

/// `scheme://host[:port]` of a URL: what permission grants are keyed on.
fn origin(url: &str) -> String {
    url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/")
}

/// GNOME matches a window to a desktop entry by WM_CLASS. Each account window has its own
/// class, so a hidden entry per account gives its dock icon (the logo with its initial).
fn write_desktop_entry(id: &str, name: &str, icon: &std::path::Path) {
    let Ok(exe) = config::self_exe() else { return };
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={} · {name}\nExec={}\nIcon={}\nNoDisplay=true\nStartupWMClass={}-{id}\n",
        config::APP_NAME,
        exe.display(),
        icon.display(),
        config::APP,
    );
    let path = config::desktop_entry(id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, entry);
}

fn download_dir() -> PathBuf {
    dirs::download_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
}

fn download_done(path: PathBuf, ok: bool, appname: String) {
    thread::spawn(move || {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut n = notify_rust::Notification::new();
        n.appname(&appname).icon("folder-download");
        if !ok {
            let _ = n.summary("Download failed").body(&name).show();
            return;
        }
        n.summary("Download complete").body(&name).action("default", "Open");
        if let Ok(h) = n.show() {
            h.wait_for_action(|a| {
                if a == "default" {
                    let _ = open::that_detached(&path);
                }
            });
        }
    });
}

struct Chrome {
    child: Child,
    to: File,
    next_id: u64,
}

impl Chrome {
    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> u64 {
        self.next_id += 1;
        let mut msg = json!({ "id": self.next_id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let mut bytes = msg.to_string().into_bytes();
        bytes.push(0);
        if let Err(e) = self.to.write_all(&bytes) {
            eprintln!("cdp write: {e}");
        }
        self.next_id
    }

    fn window_state(&mut self, window: Option<i64>, state: &str) {
        if let Some(w) = window {
            self.send("Browser.setWindowBounds", json!({ "windowId": w, "bounds": { "windowState": state } }), None);
        }
    }
}

/// Collect garbage and have every Chrome process drop caches, as under memory pressure.
/// WhatsApp keeps running; only rebuildable data (decoded images, code caches) goes.
fn trim(c: &mut Chrome, session: Option<&str>) {
    if let Some(s) = session {
        c.send("HeapProfiler.collectGarbage", json!({}), Some(s));
        c.send("Memory.simulatePressureNotification", json!({ "level": "critical" }), Some(s));
    }
}

/// Start Chrome with the DevTools pipe on fds 3 (commands in) and 4 (replies out).
fn launch(id: &str, url: &str, n: u32, tx: &Sender<Ev>) -> Option<Chrome> {
    let profile = config::account_dir(id).join("chrome");
    let custom = std::env::var("PARLEY_BROWSER").ok();
    for bin in custom.as_deref().into_iter().chain(BROWSERS.iter().copied()) {
        let (cmd_r, cmd_w) = std::io::pipe().ok()?;
        let (out_r, out_w) = std::io::pipe().ok()?;
        let (r, w) = (cmd_r.as_raw_fd(), out_w.as_raw_fd());
        let mut cmd = Command::new(bin);
        cmd.arg(format!("--app={url}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            // Its own WM_CLASS: each account keeps its own dock entry, as before.
            .arg(format!("--class={}-{id}", config::APP))
            .args(FLAGS)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        // SAFETY: only async-signal-safe libc calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                // Move both ends above 10 first, so dup2 onto 3/4 never hits a same-number fd
                // (which would keep its close-on-exec flag).
                let a = libc::fcntl(r, libc::F_DUPFD, 10);
                let b = libc::fcntl(w, libc::F_DUPFD, 10);
                if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // Chrome goes when this process goes, even if the manager has to kill it.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(child) => {
                drop((cmd_r, out_w)); // Chrome's ends: EOF on out_r now means Chrome is gone.
                let tx = tx.clone();
                thread::spawn(move || {
                    let mut rd = BufReader::new(out_r);
                    let mut buf = Vec::new();
                    while matches!(rd.read_until(0, &mut buf), Ok(k) if k > 0) {
                        if buf.last() == Some(&0) {
                            buf.pop();
                        }
                        if let Ok(v) = serde_json::from_slice(&buf) {
                            if tx.send(Ev::Cdp(v)).is_err() {
                                return;
                            }
                        }
                        buf.clear();
                    }
                    let _ = tx.send(Ev::CdpEof(n));
                });
                return Some(Chrome { child, to: File::from(OwnedFd::from(cmd_w)), next_id: 0 });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => eprintln!("start {bin}: {e}"),
        }
    }
    None
}

/// Per-launch setup: watch targets (title, popups), grant what calls and notifications need
/// (anything not listed is denied), and route downloads so Parley can announce them.
fn setup(c: &mut Chrome, origin: &str) {
    c.send("Target.setDiscoverTargets", json!({ "discover": true }), None);
    c.send(
        "Browser.grantPermissions",
        json!({ "origin": origin, "permissions": [
            "notifications", "audioCapture", "videoCapture", "displayCapture",
            "clipboardReadWrite", "clipboardSanitizedWrite",
            // Persistent storage, so the browser never evicts the login.
            "durableStorage"
        ]}),
        None,
    );
    c.send(
        "Browser.setDownloadBehavior",
        json!({ "behavior": "allow", "downloadPath": download_dir(), "eventsEnabled": true }),
        None,
    );
}

pub fn run(id: &str, hidden: bool) {
    let Some(acc) = config::load().into_iter().find(|a| a.id == id) else {
        eprintln!("unknown account {id}");
        std::process::exit(2);
    };
    let title = format!("Parley · {}{}", acc.name, if config::DEV { " (Dev)" } else { "" });

    let badge = icon::Badge { color: config::parse_color(&acc.color), letter: config::initial(&acc.name) };
    let icon_png = config::account_dir(id).join("icon.png");
    let _ = icon::write_png(&icon_png, 128, Some(&badge));
    write_desktop_entry(id, &acc.name, &icon_png);

    // Dev builds can point an account at a local test page (notification/link checks).
    let url = config::DEV.then(|| std::env::var("PARLEY_URL").ok()).flatten().unwrap_or_else(|| URL.to_string());

    let start = origin(&url);
    let (tx, rx) = mpsc::channel();
    // Commands from the manager. EOF means the manager is gone: quit with it.
    {
        let tx = tx.clone();
        thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if tx.send(Ev::Cmd(line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Ev::StdinEof);
        });
    }

    // A hidden account frees what it can: soon after start (WhatsApp has loaded), then every
    // 10 minutes.
    {
        let tx = tx.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(90));
            while tx.send(Ev::Trim).is_ok() {
                thread::sleep(Duration::from_secs(600));
            }
        });
    }

    let mut launches = 1;
    let Some(mut chrome) = launch(id, &url, launches, &tx) else {
        let _ = notify_rust::Notification::new()
            .appname(&title)
            .icon(&icon_png.to_string_lossy())
            .summary("Parley needs Chrome")
            .body("Install Google Chrome, Chromium, Brave or Edge, or set PARLEY_BROWSER.")
            .show();
        std::process::exit(1);
    };
    setup(&mut chrome, &start);

    let mut minimize_on_load = hidden;
    let mut page: Option<String> = None;
    let mut session: Option<String> = None;
    let mut window: Option<i64> = None;
    let mut pending: HashMap<u64, Pending> = HashMap::new();
    let mut downloads: HashMap<String, PathBuf> = HashMap::new();
    let mut last_unread = None;
    let mut restarts: Vec<Instant> = Vec::new();
    let mut hidden = hidden;
    emit(if hidden { "state background" } else { "state open" });

    for ev in rx {
        match ev {
            Ev::Cmd(cmd) => match cmd.trim() {
                "focus" => {
                    hidden = false;
                    chrome.window_state(window, "normal");
                    if let Some(p) = page.clone() {
                        chrome.send("Target.activateTarget", json!({ "targetId": p }), None);
                    }
                    emit("state open");
                }
                "hide" => {
                    hidden = true;
                    chrome.window_state(window, "minimized");
                    trim(&mut chrome, session.as_deref());
                    emit("state background");
                }
                "reload" => {
                    if let Some(s) = session.clone() {
                        chrome.send("Page.reload", json!({}), Some(&s));
                    }
                }
                "quit" => break,
                _ => {}
            },
            Ev::StdinEof => break,
            Ev::CdpEof(n) if n == launches => {
                // The user closed the window, or Chrome crashed. Closing means "background",
                // as before: start it again minimized so notifications keep coming.
                let _ = chrome.child.wait();
                restarts.retain(|t| t.elapsed() < Duration::from_secs(60));
                restarts.push(Instant::now());
                if restarts.len() > 5 {
                    eprintln!("chrome keeps exiting; giving up");
                    std::process::exit(1);
                }
                launches += 1;
                let Some(c) = launch(id, &url, launches, &tx) else { std::process::exit(1) };
                chrome = c;
                setup(&mut chrome, &start);
                (page, session, window, minimize_on_load) = (None, None, None, true);
                pending.clear();
                hidden = true;
                emit("state background");
            }
            Ev::CdpEof(_) => {}
            Ev::Trim if hidden => trim(&mut chrome, session.as_deref()),
            Ev::Trim => {}
            Ev::Cdp(msg) => {
                if let Some(e) = msg.get("error") {
                    eprintln!("cdp error: {e}");
                }
                if let Some(kind) = msg["id"].as_u64().and_then(|i| pending.remove(&i)) {
                    match kind {
                        Pending::Attach => {
                            session = msg["result"]["sessionId"].as_str().map(String::from);
                            if let Some(s) = session.clone() {
                                // Binding calls need the Runtime domain on; the per-document script, Page.
                                chrome.send("Runtime.enable", json!({}), Some(&s));
                                chrome.send("Page.enable", json!({}), Some(&s));
                                chrome.send("Runtime.addBinding", json!({ "name": BINDING }), Some(&s));
                                chrome.send("Page.addScriptToEvaluateOnNewDocument", json!({ "source": TITLE_JS }), Some(&s));
                                chrome.send("Runtime.evaluate", json!({ "expression": TITLE_JS }), Some(&s));
                            }
                        }
                        Pending::Window => {
                            window = msg["result"]["windowId"].as_i64();
                            if std::mem::take(&mut minimize_on_load) {
                                chrome.window_state(window, "minimized");
                            }
                        }
                    }
                    continue;
                }
                let p = &msg["params"];
                match msg["method"].as_str().unwrap_or("") {
                    "Target.targetCreated" | "Target.targetInfoChanged" => {
                        let info = &p["targetInfo"];
                        if info["type"] != "page" {
                            continue;
                        }
                        let tid = info["targetId"].as_str().unwrap_or("").to_string();
                        let turl = info["url"].as_str().unwrap_or("");
                        if page.is_none() && info["openerId"].is_null() {
                            page = Some(tid.clone());
                            let i = chrome.send("Target.attachToTarget", json!({ "targetId": tid, "flatten": true }), None);
                            pending.insert(i, Pending::Attach);
                            let i = chrome.send("Browser.getWindowForTarget", json!({ "targetId": tid }), None);
                            pending.insert(i, Pending::Window);
                        }
                        let left = (turl.starts_with("http://") || turl.starts_with("https://"))
                            && origin(turl) != start
                            && !is_whatsapp(turl);
                        if page.as_deref() == Some(tid.as_str()) {
                            // A link followed in the main window: open it outside and go back.
                            if let (true, Some(s)) = (left, session.clone()) {
                                open_external(turl);
                                chrome.send("Page.navigate", json!({ "url": url }), Some(&s));
                            }
                        } else if is_external_scheme(turl) && !is_whatsapp(turl) {
                            // A link WhatsApp opened in a new window: hand it to the default browser.
                            open_external(turl);
                            chrome.send("Target.closeTarget", json!({ "targetId": tid }), None);
                        }
                    }
                    "Runtime.bindingCalled" if p["name"] == BINDING => {
                        let n = unread_from_title(p["payload"].as_str().unwrap_or(""));
                        if last_unread != Some(n) {
                            last_unread = Some(n);
                            emit(&format!("unread {n}"));
                        }
                    }
                    "Target.targetDestroyed" if p["targetId"].as_str() == page.as_deref() => {
                        (page, session, window) = (None, None, None);
                    }
                    "Browser.downloadWillBegin" => {
                        let name = p["suggestedFilename"].as_str().unwrap_or("download");
                        downloads.insert(p["guid"].as_str().unwrap_or("").into(), download_dir().join(name));
                    }
                    "Browser.downloadProgress" => {
                        let state = p["state"].as_str().unwrap_or("");
                        if state != "inProgress" {
                            if let Some(path) = downloads.remove(p["guid"].as_str().unwrap_or("")) {
                                download_done(path, state == "completed", title.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Quit: close Chrome and wait for it, so a following "remove" never wipes a live profile.
    chrome.send("Browser.close", json!({}), None);
    let deadline = Instant::now() + Duration::from_millis(2500);
    while matches!(chrome.child.try_wait(), Ok(None)) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    let _ = chrome.child.kill();
    let _ = chrome.child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(is_whatsapp("https://web.whatsapp.com/"));
        assert!(is_whatsapp("https://mmg.whatsapp.net/x?y"));
        assert!(!is_whatsapp("https://whatsapp.com.evil.io/"));
        assert!(!is_whatsapp("https://web.whatsapp.com@evil.io/"));
        assert!(!is_whatsapp("https://evil.io/#web.whatsapp.com"));
        assert!(!is_external_scheme("blob:https://web.whatsapp.com/123"));
        assert!(!is_external_scheme("file:///etc/passwd"));
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://web.whatsapp.com/"), "https://web.whatsapp.com");
        assert_eq!(origin("http://127.0.0.1:8765/x/y"), "http://127.0.0.1:8765");
    }

    #[test]
    fn unread() {
        assert_eq!(unread_from_title("(3) WhatsApp"), 3);
        assert_eq!(unread_from_title("WhatsApp"), 0);
        assert_eq!(unread_from_title("(x) WhatsApp"), 0);
    }
}
