//! Account list and on-disk locations.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

/// Flavour. Debug builds (and `--features dev`) are "dev": their own config, data,
/// socket, app id and WM_CLASS, so they never touch the real logins and can run
/// next to the installed release build.
pub const DEV: bool = cfg!(any(debug_assertions, feature = "dev"));
pub const APP: &str = if DEV { "parley-dev" } else { "parley" };
pub const APP_NAME: &str = if DEV { "Parley (Dev)" } else { "Parley" };
pub const APP_ID: &str = if DEV {
    "com.parley.app.dev"
} else {
    "com.parley.app"
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub color: String,
}

fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP)
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP)
}

/// Cookies, IndexedDB and cache of one account. Each account is fully isolated.
pub fn account_dir(id: &str) -> PathBuf {
    data_dir().join("accounts").join(id)
}

/// This program's path. After an update replaced the file, Linux reports it as
/// "<path> (deleted)": the new file at the same path is the one to start.
pub fn self_exe() -> std::io::Result<PathBuf> {
    let p = std::env::current_exe()?;
    Ok(p.to_str()
        .and_then(|s| s.strip_suffix(" (deleted)"))
        .map(PathBuf::from)
        .unwrap_or(p))
}

/// Hidden desktop entry that gives an account window its dock icon.
pub fn desktop_entry(id: &str) -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("applications")
        .join(format!("{APP}-{id}.desktop"))
}

fn accounts_file() -> PathBuf {
    config_dir().join("accounts.json")
}

pub fn load() -> Vec<Account> {
    fs::read(accounts_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Account>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|a| valid_id(&a.id))
        .collect()
}

pub fn save(accounts: &[Account]) -> io::Result<()> {
    let file = accounts_file();
    fs::create_dir_all(file.parent().unwrap())?;
    // Write then rename, so a crash never leaves a half-written account list.
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(accounts)?)?;
    fs::rename(tmp, file)
}

pub fn new_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("a{ms:x}")
}

/// Ids end up in file paths and GTK application ids, so only `a` + hex is accepted.
pub fn valid_id(id: &str) -> bool {
    id.len() > 1
        && id.len() <= 24
        && id.starts_with('a')
        && id[1..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn initial(name: &str) -> char {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().next().unwrap_or(c))
        .unwrap_or('?')
}

/// `#rrggbb` to 0..1 floats; anything else falls back to coral.
pub fn parse_color(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim_start_matches('#');
    let p = |i: usize| {
        u8::from_str_radix(h.get(i..i + 2)?, 16)
            .ok()
            .map(|v| v as f64 / 255.0)
    };
    match (h.len(), p(0), p(2), p(4)) {
        (6, Some(r), Some(g), Some(b)) => (r, g, b),
        _ => (0.976, 0.451, 0.388),
    }
}

pub fn clean_color(hex: &str) -> String {
    let (r, g, b) = parse_color(hex);
    format!(
        "#{:02x}{:02x}{:02x}",
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(valid_id(&new_id()));
        assert!(!valid_id("a../../etc"));
        assert!(!valid_id("b12"));
        assert!(!valid_id("a"));
    }

    #[test]
    fn initials_and_colors() {
        assert_eq!(initial("  test"), 'T');
        assert_eq!(initial("🙂"), '?');
        assert_eq!(clean_color("#FA7A6B"), "#fa7a6b");
        assert_eq!(clean_color("javascript:alert(1)"), "#f97363");
    }
}
