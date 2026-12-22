use std::fs;
use std::io::{self, IsTerminal};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const APP: &str = "hexin";
pub const SHELL_CONFIG: &str = "hexin";

pub const DEFAULT_CONFIGS_SRC: &str = "/usr/share/hexin/configs";
pub const DEFAULT_BIN_SRC: &str = "/usr/share/hexin/bin";

/// Config directories (relative to ~/.config) that belong to Hexin.
pub const CONFIG_DIRS: &[&str] = &[
    "hypr",
    "quickshell",
    "hexin",
    "matugen",
    "kitty",
    "gtk-3.0",
    "gtk-4.0",
];

/// Files (relative to $HOME) that are part of Hexin but live outside ~/.config.
pub const EXTRA_FILES: &[&str] = &[
    ".local/bin/hexin-theme-sync",
    ".local/bin/hexin-matugen-apply",
    ".local/bin/hexin-snapshot",
    ".local/bin/hexin-diagnostics",
    ".local/bin/hexin-sddm-theme",
];

/// Files that `materialize` never overwrites unless `--force-settings` is used.
pub const PROTECTED_FILES: &[&str] = &["hexin/settings.json", "hypr/hexin/settings.lua"];

// ───────────────────────────── paths ─────────────────────────────

pub fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn home() -> Result<PathBuf> {
    env_path("HOME").ok_or_else(|| "HOME is not set".into())
}

pub fn config_root() -> Result<PathBuf> {
    match env_path("XDG_CONFIG_HOME") {
        Some(path) => Ok(path),
        None => Ok(home()?.join(".config")),
    }
}

pub fn data_root() -> Result<PathBuf> {
    match env_path("XDG_DATA_HOME") {
        Some(path) => Ok(path),
        None => Ok(home()?.join(".local/share")),
    }
}

pub fn state_root() -> Result<PathBuf> {
    match env_path("XDG_STATE_HOME") {
        Some(path) => Ok(path),
        None => Ok(home()?.join(".local/state")),
    }
}

pub fn backups_root() -> Result<PathBuf> {
    Ok(data_root()?.join(APP).join("backups"))
}

pub fn settings_path() -> Result<PathBuf> {
    Ok(config_root()?.join(APP).join("settings.json"))
}

pub fn shell_log_path() -> Result<PathBuf> {
    Ok(state_root()?.join(APP).join("shell.log"))
}

pub fn user_shell_dir() -> Result<PathBuf> {
    Ok(config_root()?.join("quickshell").join(SHELL_CONFIG))
}

pub fn packaged_shell_dir() -> PathBuf {
    Path::new(DEFAULT_CONFIGS_SRC)
        .join("quickshell")
        .join(SHELL_CONFIG)
}

/// Resolve the preferred Hexin Quickshell directory:
/// explicit override -> ~/.config/quickshell/hexin -> /usr/share/hexin/configs/quickshell/hexin.
pub fn resolve_shell_dir(explicit: Option<&Path>) -> Result<(PathBuf, bool)> {
    if let Some(dir) = explicit {
        if !dir.is_dir() {
            return Err(format!("shell directory not found: {}", dir.display()).into());
        }
        return Ok((dir.to_path_buf(), false));
    }

    let user = user_shell_dir()?;
    if user.join("shell.qml").is_file() {
        return Ok((user, true));
    }

    let pkg = packaged_shell_dir();
    if pkg.join("shell.qml").is_file() {
        return Ok((pkg, false));
    }

    Err(format!(
        "Hexin shell config not found at {} or {} (run `hexin materialize` first)",
        user.display(),
        pkg.display()
    )
    .into())
}

/// Find a packaged helper script in PATH, ~/.local/bin, or /usr/share/hexin/bin.
pub fn resolve_helper(name: &str) -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Ok(h) = home() {
        let local = h.join(".local/bin").join(name);
        if is_executable_file(&local) {
            return Some(local);
        }
    }
    let pkg = Path::new(DEFAULT_BIN_SRC).join(name);
    if is_executable_file(&pkg) {
        return Some(pkg);
    }
    None
}

pub fn expand_tilde(raw: &str, home_dir: &Path) -> PathBuf {
    if raw == "~" {
        return home_dir.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir.join(rest);
    }
    PathBuf::from(raw)
}

pub fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("hexin-tmp-{}", std::process::id()));
    fs::write(&tmp, content)
        .map_err(|error| format!("could not write {}: {error}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("could not replace {}: {error}", path.display())
    })?;
    Ok(())
}

// ───────────────────────────── binaries & colors ─────────────────────────────

pub fn bin_in_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| is_executable_file(&dir.join(bin))))
        .unwrap_or(false)
}

pub fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn use_color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && io::stdout().is_terminal()
}

pub fn green(text: &str) -> String {
    paint(text, "80;220;120")
}

pub fn yellow(text: &str) -> String {
    paint(text, "245;195;60")
}

pub fn red(text: &str) -> String {
    paint(text, "240;80;80")
}

pub fn cyan(text: &str) -> String {
    paint(text, "90;190;250")
}

pub fn dim(text: &str) -> String {
    paint(text, "150;155;170")
}

pub fn paint(text: &str, rgb: &str) -> String {
    if use_color() {
        format!("\x1b[38;2;{rgb}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn warn(message: &str) {
    eprintln!("{} {message}", yellow("WARN"));
}

pub fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
