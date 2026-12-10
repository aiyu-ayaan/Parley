//! The manager window: account list, one child process per account, tray icon.
use crate::{config, config::Account, icon};
use gtk::prelude::*;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::{
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::unix::{EventLoopBuilderExtUnix, WindowExtUnix},
    window::{Icon, Window, WindowBuilder},
};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
    TrayIcon, TrayIconBuilder,
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix};

const UI: &str = include_str!("../ui/manager.html");

enum Ev {
    Ipc(String),
    Child(String, String),
    ChildExit(String),
    StopTimeout(String, u32),
    Menu(MenuId),
    Show,
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    open: bool,
    stopping: bool,
    unread: u32,
}

impl Running {
    fn send(&mut self, cmd: &str) {
        let _ = writeln!(self.stdin, "{cmd}");
        let _ = self.stdin.flush();
    }
}

/// Raise the window. Uses the X server time so GNOME's focus-stealing
/// prevention raises it instead of showing "window is ready".
fn present(window: &Window) {
    window.set_visible(true);
    let gw = window.gtk_window();
    let ts = gw
        .window()
        .and_then(|w| w.downcast::<gdkx11::X11Window>().ok())
        .map(|w| gdkx11::functions::x11_get_server_time(&w))
        .unwrap_or(0);
    gw.present_with_time(ts);
}

/// The manager page exists only while its window is shown: a hidden manager keeps no
/// WebKit web process (about 100 MB) alive.
fn build_page(window: &Window, proxy: &EventLoopProxy<Ev>) -> Option<WebView> {
    let proxy = proxy.clone();
    WebViewBuilder::new()
        .with_html(UI)
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |req| {
            let _ = proxy.send_event(Ev::Ipc(req.body().clone()));
        })
        .build_gtk(window.default_vbox()?)
        .map_err(|e| eprintln!("manager page: {e}"))
        .ok()
}

fn show(window: &Window, page: &mut Option<WebView>, proxy: &EventLoopProxy<Ev>) {
    if page.is_none() {
        *page = build_page(window, proxy);
    }
    present(window);
}

fn socket_path() -> PathBuf {
    dirs::runtime_dir().unwrap_or_else(std::env::temp_dir).join(format!("{}.sock", config::APP))
}

/// Every account runs in its own process group with its WebKit helpers, so stopping it can
/// also end a helper that hangs on (a web process stuck in a GPU driver does).
fn kill_group(pid: u32) {
    // SAFETY: plain kill(2); a negative pid addresses the group the account leads.
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
}

fn spawn(id: &str, background: bool, proxy: &EventLoopProxy<Ev>) -> std::io::Result<Running> {
    let mut cmd = Command::new(config::self_exe()?);
    cmd.args(["--account", id]).stdin(Stdio::piped()).stdout(Stdio::piped()).process_group(0);
    if background {
        cmd.arg("--background");
    }
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let (id, proxy) = (id.to_string(), proxy.clone());
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = proxy.send_event(Ev::Child(id.clone(), line));
        }
        let _ = proxy.send_event(Ev::ChildExit(id));
    });
    Ok(Running { child, stdin, open: !background, stopping: false, unread: 0 })
}

/// Ask a child to quit, kill it if it hangs, then run `after` (off the UI thread).
fn stop_then(mut r: Running, after: impl FnOnce() + Send + 'static) {
    r.send("quit");
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(r.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(100));
        }
        kill_group(r.child.id());
        let _ = r.child.wait();
        after();
    });
}

fn status(r: Option<&Running>) -> &'static str {
    match r {
        None => "stopped",
        Some(r) if r.stopping => "stopping",
        Some(r) if r.open => "open",
        Some(_) => "background",
    }
}

fn tray_menu(accounts: &[Account], running: &HashMap<String, Running>) -> Menu {
    let menu = Menu::new();
    let _ = menu.append(&MenuItem::with_id("show", "Open manager", true, None));
    if !accounts.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    for a in accounts {
        let unread = running.get(&a.id).map_or(0, |r| r.unread);
        let label = if unread > 0 { format!("{} ({unread})", a.name) } else { a.name.clone() };
        let _ = menu.append(&MenuItem::with_id(format!("acc:{}", a.id), label, true, None));
    }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id("quit", "Quit", true, None));
    menu
}

pub fn run(background: bool) {
    // Single instance: a second launch just shows the running manager.
    let sock = socket_path();
    if let Ok(mut s) = UnixStream::connect(&sock) {
        let _ = s.write_all(b"show\n");
        return;
    }
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock);

    gtk::glib::set_prgname(Some(config::APP));
    let mut builder = EventLoopBuilder::<Ev>::with_user_event();
    builder.with_app_id(config::APP_ID);
    let event_loop = builder.build();
    let proxy = event_loop.create_proxy();

    if let Ok(listener) = listener {
        let proxy = proxy.clone();
        thread::spawn(move || {
            for _ in listener.incoming() {
                let _ = proxy.send_event(Ev::Show);
            }
        });
    }

    let window = WindowBuilder::new()
        .with_title(config::APP_NAME)
        .with_inner_size(LogicalSize::new(980.0, 660.0))
        .with_min_inner_size(LogicalSize::new(640.0, 460.0))
        .with_window_icon(Icon::from_rgba(icon::rgba(128, None, false), 128, 128).ok())
        .with_visible(!background)
        .build(&event_loop)
        .expect("create window");

    let mut webview = if background { None } else { build_page(&window, &proxy) };

    {
        let proxy = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = proxy.send_event(Ev::Menu(e.id));
        }));
    }

    let mut accounts = config::load();
    let mut running: HashMap<String, Running> = HashMap::new();
    // Every account starts in the background, so notifications work from the first second.
    for a in &accounts {
        match spawn(&a.id, true, &proxy) {
            Ok(r) => {
                running.insert(a.id.clone(), r);
            }
            Err(e) => eprintln!("start {}: {e}", a.name),
        }
    }

    let mut tray: Option<TrayIcon> = None;
    let mut tray_unread: Option<u32> = None;

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let mut changed = false;
        let mut select: Option<String> = None;

        match event {
            Event::NewEvents(tao::event::StartCause::Init) => {
                // The tray needs GTK running, so it is built on the first loop turn.
                tray = TrayIconBuilder::new()
                    .with_icon(tray_icon::Icon::from_rgba(icon::rgba(64, None, false), 64, 64).expect("tray icon"))
                    .with_tooltip(config::APP_NAME)
                    .with_menu(Box::new(tray_menu(&accounts, &running)))
                    .build()
                    .map_err(|e| eprintln!("tray: {e}"))
                    .ok();
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                window.set_visible(false);
                webview = None;
            }
            Event::UserEvent(Ev::Show) => show(&window, &mut webview, &proxy),
            Event::UserEvent(Ev::Menu(id)) => match id.as_ref() {
                "show" => show(&window, &mut webview, &proxy),
                "quit" => *flow = ControlFlow::Exit,
                other => {
                    if let Some(aid) = other.strip_prefix("acc:") {
                        focus_account(aid, &mut running, &proxy);
                        changed = true;
                    }
                }
            },
            Event::UserEvent(Ev::Child(id, line)) => {
                if let Some(r) = running.get_mut(&id) {
                    match line.split_once(' ') {
                        Some(("state", s)) => r.open = s == "open",
                        Some(("unread", n)) => r.unread = n.parse().unwrap_or(0),
                        _ => {}
                    }
                    changed = true;
                }
            }
            Event::UserEvent(Ev::ChildExit(id)) => {
                // stdout closed: the process is gone or going. Reap it off the UI thread, then
                // end any helper it left behind.
                if let Some(mut r) = running.remove(&id) {
                    thread::spawn(move || {
                        let _ = r.child.wait();
                        kill_group(r.child.id());
                    });
                }
                changed = true;
            }
            Event::UserEvent(Ev::StopTimeout(id, pid)) => {
                // Still there after the grace period: end it. The pid is safe to signal: the
                // child stays unreaped (a zombie at worst) while it is in `running`.
                if running.get(&id).is_some_and(|r| r.stopping && r.child.id() == pid) {
                    kill_group(pid);
                }
            }
            Event::UserEvent(Ev::Ipc(body)) => {
                let msg: Value = serde_json::from_str(&body).unwrap_or_default();
                let id = msg["id"].as_str().unwrap_or("").to_string();
                match msg["cmd"].as_str().unwrap_or("") {
                    "ready" => changed = true,
                    "add" => {
                        let name: String = msg["name"].as_str().unwrap_or("").trim().chars().take(40).collect();
                        if !name.is_empty() {
                            let acc = Account {
                                id: config::new_id(),
                                name,
                                color: config::clean_color(msg["color"].as_str().unwrap_or("")),
                            };
                            accounts.push(acc.clone());
                            if let Err(e) = config::save(&accounts) {
                                eprintln!("save accounts: {e}");
                            }
                            match spawn(&acc.id, false, &proxy) {
                                Ok(r) => {
                                    running.insert(acc.id.clone(), r);
                                }
                                Err(e) => eprintln!("start {}: {e}", acc.name),
                            }
                            select = Some(acc.id);
                            changed = true;
                        }
                    }
                    "focus" | "start" if accounts.iter().any(|a| a.id == id) => {
                        focus_account(&id, &mut running, &proxy);
                        changed = true;
                    }
                    "hide" => {
                        if let Some(r) = running.get_mut(&id) {
                            r.send("hide");
                        }
                    }
                    "stop" => {
                        if let Some(r) = running.get_mut(&id) {
                            r.stopping = true;
                            r.send("quit");
                            let (proxy, pid) = (proxy.clone(), r.child.id());
                            thread::spawn(move || {
                                thread::sleep(Duration::from_secs(3));
                                let _ = proxy.send_event(Ev::StopTimeout(id, pid));
                            });
                            changed = true;
                        }
                    }
                    "rename" => {
                        let name: String = msg["name"].as_str().unwrap_or("").trim().chars().take(40).collect();
                        if let (false, Some(a)) = (name.is_empty(), accounts.iter_mut().find(|a| a.id == id)) {
                            a.name = name;
                            let _ = config::save(&accounts);
                            changed = true;
                        }
                    }
                    "remove" => {
                        if let Some(pos) = accounts.iter().position(|a| a.id == id) {
                            accounts.remove(pos);
                            if let Err(e) = config::save(&accounts) {
                                eprintln!("save accounts: {e}");
                            }
                            // Delete the login data only after the process is gone.
                            let dir = config::account_dir(&id);
                            let entry = config::desktop_entry(&id);
                            let wipe = move || {
                                let _ = std::fs::remove_dir_all(dir);
                                let _ = std::fs::remove_file(entry);
                            };
                            match running.remove(&id) {
                                Some(r) => stop_then(r, wipe),
                                None => wipe(),
                            }
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
            Event::LoopDestroyed => {
                for r in running.values_mut() {
                    r.send("quit");
                }
                let _ = std::fs::remove_file(socket_path());
            }
            _ => {}
        }

        if changed {
            let list: Vec<Value> = accounts
                .iter()
                .map(|a| {
                    let r = running.get(&a.id);
                    json!({
                        "id": a.id,
                        "name": a.name,
                        "color": a.color,
                        "initial": config::initial(&a.name).to_string(),
                        "status": status(r),
                        "unread": r.map_or(0, |r| r.unread),
                    })
                })
                .collect();
            let state = json!({ "accounts": list, "select": select, "dev": config::DEV });
            if let Some(w) = &webview {
                let _ = w.evaluate_script(&format!("window.render({state})"));
            }

            let total: u32 = running.values().map(|r| r.unread).sum();
            if let Some(t) = &tray {
                let _ = t.set_menu(Some(Box::new(tray_menu(&accounts, &running))));
                if tray_unread != Some(total) {
                    tray_unread = Some(total);
                    let _ = t.set_icon(tray_icon::Icon::from_rgba(icon::rgba(64, None, total > 0), 64, 64).ok());
                    let tip = if total > 0 { format!("{} · {total} unread", config::APP_NAME) } else { config::APP_NAME.into() };
                    let _ = t.set_tooltip(Some(tip));
                }
            }
        }
    });
}

fn focus_account(id: &str, running: &mut HashMap<String, Running>, proxy: &EventLoopProxy<Ev>) {
    if !config::valid_id(id) {
        return;
    }
    match running.get_mut(id) {
        Some(r) if r.stopping => {}
        Some(r) => r.send("focus"),
        None => match spawn(id, false, proxy) {
            Ok(r) => {
                running.insert(id.to_string(), r);
            }
            Err(e) => eprintln!("start {id}: {e}"),
        },
    }
}
