mod account;
mod config;
mod icon;
mod manager;

fn main() {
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
    match args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)) {
        Some(id) if config::valid_id(id) => account::run(id, hidden),
        Some(id) => {
            eprintln!("invalid account id: {id}");
            std::process::exit(2);
        }
        None => manager::run(hidden),
    }
}
