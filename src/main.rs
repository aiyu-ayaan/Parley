mod account;
mod config;
mod icon;
mod manager;

/// Hybrid NVIDIA laptops: WebKit's web process crashes inside the NVIDIA EGL driver
/// (SIGSEGV in libnvidia-eglcore), which freezes the page on its last frame. When another
/// GPU is present, web content renders on it through Mesa instead. Runs before any thread
/// starts, so every WebKit process inherits it; a value the user set is kept.
fn avoid_nvidia_egl() {
    const MESA: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
    use std::{env, fs, path::Path};
    if env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_some()
        || env::var_os("__EGL_VENDOR_LIBRARY_DIRS").is_some()
    {
        return;
    }
    let other_gpu = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_name().to_string_lossy().starts_with("renderD")
                && fs::read_to_string(e.path().join("device/vendor"))
                    .is_ok_and(|v| v.trim() != "0x10de")
        });
    if Path::new("/proc/driver/nvidia/version").exists() && other_gpu && Path::new(MESA).exists() {
        env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", MESA);
    }
}

fn main() {
    avoid_nvidia_egl();
    let args: Vec<String> = std::env::args().collect();
    let hidden = args.iter().any(|a| a == "--background");
    // Used by install.sh to put the app icon where the desktop entry finds it:
    // `--export-icon <path> [size]`, size defaults to 256.
    if let Some(i) = args.iter().position(|a| a == "--export-icon") {
        let Some(path) = args.get(i + 1) else {
            eprintln!("usage: --export-icon <path> [size]");
            std::process::exit(2);
        };
        let size = match args.get(i + 2).map(|s| s.parse::<i32>()) {
            None => 256,
            Some(Ok(n)) if (16..=1024).contains(&n) => n,
            Some(_) => {
                eprintln!("icon size must be 16..=1024");
                std::process::exit(2);
            }
        };
        icon::write_png(std::path::Path::new(path), size, None).expect("write icon");
        return;
    }
    match args
        .iter()
        .position(|a| a == "--account")
        .and_then(|i| args.get(i + 1))
    {
        Some(id) if config::valid_id(id) => account::run(id, hidden),
        Some(id) => {
            eprintln!("invalid account id: {id}");
            std::process::exit(2);
        }
        None => manager::run(hidden),
    }
}
