//! One WhatsApp account: its own process, window, WebKit data dir and dock icon.
//!
//! The manager talks to it over a line protocol:
//! stdin  <- `focus` | `hide` | `reload` | `quit`
//! stdout -> `state open` | `state background` | `unread <n>`
use crate::{config, icon};
use gtk::prelude::*;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::{BufRead, Write},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    thread,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::unix::{EventLoopBuilderExtUnix, WindowExtUnix},
    window::{Icon, Window, WindowBuilder},
};
use webkit2gtk::{
    NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NotificationExt,
    PolicyDecisionExt, PolicyDecisionType, SecurityOrigin, SettingsExt, URIRequestExt,
    WebContextExt, WebViewExt,
};
use wry::{
    NewWindowResponse, PermissionKind, PermissionResponse, WebContext, WebViewBuilder,
    WebViewBuilderExtUnix, WebViewExtUnix,
};

const URL: &str = "https://web.whatsapp.com/";
// WhatsApp Web refuses browsers it does not know; WebKitGTK handles it fine as "Chrome".
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

enum Ev {
    Cmd(String),
    Title(String),
    NotifClicked(u32),
    Quit,
}

/// The pipe to the manager. WebKit's helper processes inherit fd 1, and a helper that
/// outlives this process would keep the pipe open, so the manager would never see it exit.
/// The pipe moves to a close-on-exec copy and fd 1 becomes stderr.
static TO_MANAGER: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

fn take_stdout() {
    use std::os::fd::AsFd;
    let Ok(fd) = std::io::stdout().as_fd().try_clone_to_owned() else {
        return;
    };
    // SAFETY: dup2 on two valid descriptors; fd 1 is only replaced, never closed.
    unsafe { libc::dup2(2, 1) };
    let _ = TO_MANAGER.set(Mutex::new(fd.into()));
}

fn emit(line: &str) {
    if let Some(out) = TO_MANAGER.get() {
        let mut out = out.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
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

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("")
}

fn is_whatsapp(url: &str) -> bool {
    let h = host(url);
    ["whatsapp.com", "whatsapp.net"]
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

fn is_external_scheme(url: &str) -> bool {
    ["http://", "https://", "mailto:", "tel:"]
        .iter()
        .any(|s| url.starts_with(s))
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
    t.strip_prefix('(')
        .and_then(|r| r.split_once(')'))
        .and_then(|(n, _)| n.trim().parse().ok())
        .unwrap_or(0)
}

/// Raise the window. Uses the X server time so GNOME's focus-stealing
/// prevention raises it instead of showing "window is ready".
pub fn present(window: &Window) {
    window.set_visible(true);
    let gw = window.gtk_window();
    let ts = gw
        .window()
        .and_then(|w| w.downcast::<gdkx11::X11Window>().ok())
        .map(|w| gdkx11::functions::x11_get_server_time(&w))
        .unwrap_or(0);
    gw.present_with_time(ts);
}

fn download_done(path: Option<PathBuf>, ok: bool, appname: String) {
    thread::spawn(move || {
        let name = path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut n = notify_rust::Notification::new();
        n.appname(&appname).icon("folder-download");
        if !ok {
            let _ = n.summary("Download failed").body(&name).show();
            return;
        }
        n.summary("Download complete")
            .body(&name)
            .action("default", "Open");
        if let (Ok(h), Some(p)) = (n.show(), path) {
            h.wait_for_action(|a| {
                if a == "default" {
                    let _ = open::that_detached(&p);
                }
            });
        }
    });
}

pub fn run(id: &str, hidden: bool) {
    take_stdout();
    let Some(acc) = config::load().into_iter().find(|a| a.id == id) else {
        eprintln!("unknown account {id}");
        std::process::exit(2);
    };

    // A WM_CLASS / app id per account: GNOME shows each account as its own dock entry.
    gtk::glib::set_prgname(Some(&format!("{}-{}", config::APP, id)));
    let mut builder = EventLoopBuilder::<Ev>::with_user_event();
    builder.with_app_id(format!("{}.{id}", config::APP_ID));
    let event_loop = builder.build();
    let proxy = event_loop.create_proxy();

    let badge = icon::Badge {
        color: config::parse_color(&acc.color),
        letter: config::initial(&acc.name),
    };
    let icon_png = config::account_dir(id).join("icon.png");
    let _ = icon::write_png(&icon_png, 128, Some(&badge));
    write_desktop_entry(id, &acc.name, &icon_png);
    let title = format!(
        "Parley · {}{}",
        acc.name,
        if config::DEV { " (Dev)" } else { "" }
    );

    let window = WindowBuilder::new()
        .with_title(&title)
        .with_inner_size(LogicalSize::new(1180.0, 800.0))
        .with_min_inner_size(LogicalSize::new(720.0, 520.0))
        .with_window_icon(Icon::from_rgba(icon::rgba(128, Some(&badge), false), 128, 128).ok())
        .with_visible(!hidden)
        .build(&event_loop)
        .expect("create window");

    // Dev builds can point an account at a local test page (notification/link checks).
    let url = config::DEV
        .then(|| std::env::var("PARLEY_URL").ok())
        .flatten()
        .unwrap_or_else(|| URL.to_string());
    let mut ctx = WebContext::new(Some(config::account_dir(id).join("webkit")));
    let title_proxy = proxy.clone();
    let dl_name = title.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_user_agent(UA)
        .with_devtools(cfg!(debug_assertions))
        .with_new_window_req_handler(|url, _| {
            open_external(&url);
            NewWindowResponse::Deny
        })
        // Calls need the mic, camera and screen sharing; `Other` is WebKit's device-info request
        // (device names in call settings). The view only ever shows WhatsApp: other sites open
        // in the browser.
        .with_permission_handler(|kind| match kind {
            PermissionKind::Notifications
            | PermissionKind::Microphone
            | PermissionKind::Camera
            | PermissionKind::DisplayCapture
            | PermissionKind::Other => PermissionResponse::Allow,
            _ => PermissionResponse::Deny,
        })
        .with_download_completed_handler(move |_, path, ok| {
            download_done(path, ok, dl_name.clone())
        })
        .with_document_title_changed_handler(move |t| {
            let _ = title_proxy.send_event(Ev::Title(t));
        })
        .build_gtk(window.default_vbox().expect("tao vbox"))
        .expect("create webview");

    let wk = webview.webview();

    // WhatsApp Web calls need WebRTC, which WebKitGTK leaves off. It only takes effect where the
    // system WebKitGTK is built with WebRTC: distribution builds (Ubuntu, Arch) are not, and
    // there RTCPeerConnection stays undefined. The ringtone must also play without a click.
    if let Some(settings) = WebViewExt::settings(&wk) {
        settings.set_enable_webrtc(true);
        settings.set_enable_media_stream(true);
        settings.set_media_playback_requires_user_gesture(false);
    }

    // Clicked links that leave WhatsApp go to the default browser.
    wk.connect_decide_policy(|_, decision, kind| {
        if kind != PolicyDecisionType::NavigationAction {
            return false;
        }
        let Some(nav) = decision.downcast_ref::<NavigationPolicyDecision>() else {
            return false;
        };
        let Some(action) = nav.navigation_action() else {
            return false;
        };
        let Some(uri) = action.request().and_then(|r| r.uri()) else {
            return false;
        };
        if action.navigation_type() == NavigationType::LinkClicked
            && !is_whatsapp(&uri)
            && is_external_scheme(&uri)
        {
            open_external(&uri);
            decision.ignore();
            return true;
        }
        false
    });

    // Grant notifications to the page's origin up front, so WhatsApp never shows its
    // "turn on notifications" banner (WebKit denies requestPermission without a click).
    if let Some(wctx) = wk.context() {
        let page = url.clone();
        let origin = move || SecurityOrigin::for_uri(&page);
        wctx.initialize_notification_permissions(&[&origin()], &[]);
        wctx.connect_initialize_notification_permissions(move |c| {
            c.initialize_notification_permissions(&[&origin()], &[])
        });
    }
    // Load only now: the grant above must be in place before the web process starts.
    let _ = webview.load_url(&url);

    // Web notifications go straight to the desktop over D-Bus; clicking one opens that chat.
    let pending: Rc<RefCell<HashMap<u32, webkit2gtk::Notification>>> = Default::default();
    {
        let pending = pending.clone();
        let by_tag: RefCell<HashMap<String, u32>> = Default::default();
        let waiting: Arc<Mutex<HashSet<u32>>> = Default::default();
        let proxy = proxy.clone();
        let appname = title.clone();
        let icon_path = icon_png.to_string_lossy().into_owned();
        wk.connect_show_notification(move |_, n| {
            let mut dn = notify_rust::Notification::new();
            dn.summary(&n.title().unwrap_or_default())
                .body(&n.body().unwrap_or_default())
                .appname(&appname)
                .icon(&icon_path)
                .action("default", "Open")
                .hint(notify_rust::Hint::Category("im.received".into()));
            // Same chat (tag) replaces its previous notification instead of stacking.
            let tag = n.tag().map(|t| t.to_string()).filter(|t| !t.is_empty());
            if let Some(prev) = tag.as_ref().and_then(|t| by_tag.borrow().get(t).copied()) {
                dn.id(prev);
            }
            match dn.show() {
                Ok(handle) => {
                    let nid = handle.id();
                    pending.borrow_mut().insert(nid, n.clone());
                    if let Some(t) = tag {
                        by_tag.borrow_mut().insert(t, nid);
                    }
                    let p = pending.clone();
                    n.connect_closed(move |closed| {
                        let mut map = p.borrow_mut();
                        if map.get(&nid) == Some(closed) {
                            map.remove(&nid);
                        }
                    });
                    let proxy = proxy.clone();
                    // One waiting thread per live desktop notification id: a chat whose notification
                    // is replaced (same id) reuses the waiter already running for it.
                    if waiting.lock().unwrap().insert(nid) {
                        let waiting = waiting.clone();
                        thread::spawn(move || {
                            handle.wait_for_action(|a| {
                                if a == "default" {
                                    let _ = proxy.send_event(Ev::NotifClicked(nid));
                                }
                            });
                            waiting.lock().unwrap().remove(&nid);
                        });
                    }
                }
                Err(e) => eprintln!("notification: {e}"),
            }
            true
        });
    }

    // Commands from the manager. EOF means the manager is gone: quit with it.
    {
        let proxy = proxy.clone();
        thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if proxy.send_event(Ev::Cmd(line)).is_err() {
                    return;
                }
            }
            let _ = proxy.send_event(Ev::Quit);
        });
    }

    emit(if hidden {
        "state background"
    } else {
        "state open"
    });
    let mut last_unread = None;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep_alive = (&webview, &ctx);
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Closing only hides: WhatsApp stays connected and keeps notifying.
                window.set_visible(false);
                emit("state background");
            }
            Event::UserEvent(Ev::Cmd(cmd)) => match cmd.trim() {
                "focus" => {
                    present(&window);
                    emit("state open");
                }
                "hide" => {
                    window.set_visible(false);
                    emit("state background");
                }
                "reload" => {
                    let _ = webview.reload();
                }
                "quit" => *flow = ControlFlow::Exit,
                _ => {}
            },
            Event::UserEvent(Ev::Quit) => *flow = ControlFlow::Exit,
            Event::UserEvent(Ev::Title(t)) => {
                let n = unread_from_title(&t);
                if last_unread != Some(n) {
                    last_unread = Some(n);
                    emit(&format!("unread {n}"));
                    window.set_title(&if n > 0 {
                        format!("({n}) {title}")
                    } else {
                        title.clone()
                    });
                }
            }
            Event::UserEvent(Ev::NotifClicked(nid)) => {
                if let Some(n) = pending.borrow_mut().remove(&nid) {
                    n.clicked();
                }
                present(&window);
                emit("state open");
            }
            _ => {}
        }
    });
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
    fn unread() {
        assert_eq!(unread_from_title("(3) WhatsApp"), 3);
        assert_eq!(unread_from_title("WhatsApp"), 0);
        assert_eq!(unread_from_title("(x) WhatsApp"), 0);
    }
}
