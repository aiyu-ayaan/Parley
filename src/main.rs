mod account;
mod config;
mod icon;
mod manager;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let hidden = args.iter().any(|a| a == "--background");
    match args.iter().position(|a| a == "--account").and_then(|i| args.get(i + 1)) {
        Some(id) if config::valid_id(id) => account::run(id, hidden),
        Some(id) => {
            eprintln!("invalid account id: {id}");
            std::process::exit(2);
        }
        None => manager::run(hidden),
    }
}
