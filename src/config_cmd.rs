use chrono::Local;
use clap::Subcommand;
use serde_json::Value;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{
    Result, atomic_write, cyan, expand_tilde, green, home, resolve_helper, settings_path, yellow,
};

pub const THEME_PRESETS: &[&str] = &[
    "Hexin",
    "Auto (Matugen)",
    "Catppuccin Mocha",
    "Catppuccin Latte",
    "Tokyo Night",
    "Gruvbox",
    "Nord",
    "Rose Pine",
    "Dracula",
];

#[derive(Subcommand)]
pub enum SettingsAction {
    /// Print the path to settings.json.
    Path,
    /// Pretty-print the current settings.json.
    Show,
    /// Read a setting by dot key (e.g. `appearance.preset`).
    Get { key: String },
    /// Update a setting by dot key (auto-parses bool/number/JSON/string).
    Set { key: String, value: String },
    /// Export settings.json to a portable file.
    Export { dst: Option<PathBuf> },
    /// Validate and import settings from a JSON file (backs up current file).
    Import { src: PathBuf },
    /// Back up and reset settings.json so the shell regenerates defaults.
    Reset {
        /// Skip the confirmation prompt.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum ThemeAction {
    /// List all built-in palette presets.
    List,
    /// Show the active theme preset and accent override.
    Current,
    /// Switch to a palette preset by name.
    Set { preset: Vec<String> },
    /// Run `hexin-theme-sync` to push the active palette to GTK/kitty/etc.
    Sync,
}

#[derive(Subcommand)]
pub enum WallpaperAction {
    /// List images in the configured wallpaper folder.
    List,
    /// Show the current wallpaper mode, path and dim value.
    Current,
    /// Set an image file as the wallpaper.
    Set { path: PathBuf },
    /// Switch back to the bundled Hexin default wallpaper.
    Default,
    /// Disable Hexin's wallpaper layer (for hyprpaper / swww).
    None,
    /// Pick a random wallpaper from the configured folder.
    Random,
    /// Set the wallpaper scrim opacity (0.0 to 0.8).
    Dim { value: f64 },
}

pub fn load_settings(path: &Path) -> Result<Value> {
    if !path.is_file() {
        return Err(format!("settings file not found: {}", path.display()).into());
    }
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))?;
    if !val.is_object() {
        return Err(format!("{} must contain a JSON object", path.display()).into());
    }
    Ok(val)
}

pub fn save_settings(path: &Path, val: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(val)?;
    text.push('\n');
    atomic_write(path, text.as_bytes())
}

pub fn parse_cli_value(raw: &str) -> Value {
    match raw {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        _ => {
            if let Ok(n) = raw.parse::<i64>() {
                return Value::from(n);
            }
            if let Ok(f) = raw.parse::<f64>()
                && f.is_finite()
            {
                return serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(raw.to_string()));
            }
            let looks_like_json = (raw.starts_with('{') && raw.ends_with('}'))
                || (raw.starts_with('[') && raw.ends_with(']'));
            if looks_like_json
                && let Ok(parsed) = serde_json::from_str::<Value>(raw)
            {
                return parsed;
            }
            Value::String(raw.to_string())
        }
    }
}

pub fn get_by_dot_path<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    let mut cur = root;
    for part in key.split('.') {
        if part.is_empty() {
            return None;
        }
        cur = cur.as_object()?.get(part)?;
    }
    Some(cur)
}

pub fn set_by_dot_path(root: &mut Value, key: &str, value: Value) -> Result<()> {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Err("key cannot be empty".into());
    }
    let mut cur = root;
    for part in &parts[..parts.len() - 1] {
        let obj = cur
            .as_object_mut()
            .ok_or_else(|| format!("cannot descend into non-object segment before `{part}`"))?;
        cur = obj
            .entry((*part).to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
    }
    let last = parts[parts.len() - 1];
    let obj = cur
        .as_object_mut()
        .ok_or_else(|| format!("parent of `{last}` is not an object"))?;
    obj.insert(last.to_string(), value);
    Ok(())
}

pub fn cmd_settings(action: SettingsAction) -> Result<()> {
    let path = settings_path()?;
    match action {
        SettingsAction::Path => {
            println!("{}", path.display());
            Ok(())
        }
        SettingsAction::Show => {
            let val = load_settings(&path)?;
            println!("{}", serde_json::to_string_pretty(&val)?);
            Ok(())
        }
        SettingsAction::Get { key } => {
            let val = load_settings(&path)?;
            let found = get_by_dot_path(&val, &key)
                .ok_or_else(|| format!("setting not found: {key}"))?;
            match found {
                Value::String(s) => println!("{s}"),
                other => println!("{other}"),
            }
            Ok(())
        }
        SettingsAction::Set { key, value } => {
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            let parsed = parse_cli_value(&value);
            set_by_dot_path(&mut val, &key, parsed.clone())?;
            save_settings(&path, &val)?;
            println!("{} {key} = {parsed}", green("set"));
            Ok(())
        }
        SettingsAction::Export { dst } => {
            let val = load_settings(&path)?;
            let home_dir = home()?;
            let dest = match dst {
                Some(p) => expand_tilde(&p.to_string_lossy(), &home_dir),
                None => {
                    let stamp = Local::now().format("%Y-%m-%d_%H%M%S");
                    home_dir.join(format!("hexin-settings-{stamp}.json"))
                }
            };
            save_settings(&dest, &val)?;
            println!("{} {}", green("exported"), dest.display());
            Ok(())
        }
        SettingsAction::Import { src } => {
            let home_dir = home()?;
            let src_path = expand_tilde(&src.to_string_lossy(), &home_dir);
            let val = load_settings(&src_path)?;
            if path.is_file() {
                let backup = path.with_file_name("settings.json.pre-import");
                fs::copy(&path, &backup)?;
                println!("{} {}", yellow("backup"), backup.display());
            }
            save_settings(&path, &val)?;
            println!("{} {} -> {}", green("imported"), src_path.display(), path.display());
            Ok(())
        }
        SettingsAction::Reset { yes } => {
            if !path.is_file() {
                println!("No settings file at {}", path.display());
                return Ok(());
            }
            if !yes {
                if !io::stdin().is_terminal() {
                    return Err("refusing to reset without --yes on non-interactive stdin".into());
                }
                print!("Reset {} to defaults? [y/N] ", path.display());
                io::stdout().flush()?;
                let mut ans = String::new();
                io::stdin().read_line(&mut ans)?;
                let ans = ans.trim().to_ascii_lowercase();
                if ans != "y" && ans != "yes" {
                    println!("Cancelled.");
                    return Ok(());
                }
            }
            let backup = path.with_file_name("settings.json.pre-reset");
            fs::copy(&path, &backup)?;
            fs::remove_file(&path)?;
            println!(
                "{} Removed {} (backup: {}); reload shell to regenerate defaults.",
                green("reset"),
                path.display(),
                backup.display()
            );
            Ok(())
        }
    }
}

pub fn match_preset(input: &str) -> Option<&'static str> {
    let q = input.trim().to_ascii_lowercase();
    if q == "unityos" {
        return Some("Hexin");
    }
    THEME_PRESETS
        .iter()
        .copied()
        .find(|p| p.to_ascii_lowercase() == q)
}

pub fn cmd_theme(action: ThemeAction) -> Result<()> {
    let path = settings_path()?;
    match action {
        ThemeAction::List => {
            let current = load_settings(&path)
                .ok()
                .and_then(|v| v.pointer("/appearance/preset").and_then(Value::as_str).map(str::to_string));
            for preset in THEME_PRESETS {
                let active = current.as_deref() == Some(*preset);
                if active {
                    println!("  {} {preset}", green("*"));
                } else {
                    println!("    {preset}");
                }
            }
            Ok(())
        }
        ThemeAction::Current => {
            let val = load_settings(&path)?;
            let preset = val
                .pointer("/appearance/preset")
                .and_then(Value::as_str)
                .unwrap_or("Hexin");
            let accent = val
                .pointer("/appearance/accent")
                .and_then(Value::as_str)
                .unwrap_or("");
            println!("Preset: {preset}");
            println!(
                "Accent: {}",
                if accent.is_empty() {
                    "(preset default)"
                } else {
                    accent
                }
            );
            Ok(())
        }
        ThemeAction::Set { preset } => {
            let joined = preset.join(" ");
            let canonical = match_preset(&joined).ok_or_else(|| {
                format!(
                    "unknown preset `{joined}` (run `hexin theme list` to see valid names)"
                )
            })?;
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            set_by_dot_path(
                &mut val,
                "appearance.preset",
                Value::String(canonical.to_string()),
            )?;
            save_settings(&path, &val)?;
            println!("{} theme preset -> {canonical}", green("set"));
            Ok(())
        }
        ThemeAction::Sync => {
            let helper = resolve_helper("hexin-theme-sync")
                .ok_or("`hexin-theme-sync` not found (run `hexin materialize` first)")?;
            let status = Command::new(&helper)
                .status()
                .map_err(|error| format!("could not run {}: {error}", helper.display()))?;
            if !status.success() {
                return Err(format!("`hexin-theme-sync` exited with {status}").into());
            }
            println!("{} Theme synced.", green("OK"));
            Ok(())
        }
    }
}

fn list_wallpaper_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let exts = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| exts.iter().any(|e| x.eq_ignore_ascii_case(e)))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    files
}

fn wallpaper_folder(val: &Value) -> Result<PathBuf> {
    let home_dir = home()?;
    let raw = val
        .pointer("/wallpaper/folder")
        .and_then(Value::as_str)
        .unwrap_or("~/Pictures/Wallpapers");
    Ok(expand_tilde(raw, &home_dir))
}

pub fn cmd_wallpaper(action: WallpaperAction) -> Result<()> {
    let path = settings_path()?;
    match action {
        WallpaperAction::List => {
            let val = load_settings(&path).unwrap_or_else(|_| Value::Object(serde_json::Map::new()));
            let folder = wallpaper_folder(&val)?;
            let files = list_wallpaper_files(&folder);
            if files.is_empty() {
                println!("No wallpapers found in {}", folder.display());
                return Ok(());
            }
            println!("{} ({}):", cyan("Wallpapers"), folder.display());
            for f in files {
                println!("  {}", f.display());
            }
            Ok(())
        }
        WallpaperAction::Current => {
            let val = load_settings(&path)?;
            let wtype = val
                .pointer("/wallpaper/type")
                .and_then(Value::as_str)
                .unwrap_or("default");
            let img = val
                .pointer("/wallpaper/image")
                .and_then(Value::as_str)
                .unwrap_or("");
            let dim = val
                .pointer("/wallpaper/dim")
                .and_then(Value::as_f64)
                .unwrap_or(0.25);
            println!("Type:   {wtype}");
            println!("Image:  {}", if img.is_empty() { "(default)" } else { img });
            println!("Dim:    {dim:.2}");
            Ok(())
        }
        WallpaperAction::Set { path: img_path } => {
            let home_dir = home()?;
            let resolved = expand_tilde(&img_path.to_string_lossy(), &home_dir);
            let abs = fs::canonicalize(&resolved)
                .map_err(|_| format!("image not found: {}", resolved.display()))?;
            if !abs.is_file() {
                return Err(format!("not a file: {}", abs.display()).into());
            }
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            set_by_dot_path(&mut val, "wallpaper.type", Value::String("image".to_string()))?;
            set_by_dot_path(
                &mut val,
                "wallpaper.image",
                Value::String(abs.to_string_lossy().into_owned()),
            )?;
            save_settings(&path, &val)?;
            println!("{} wallpaper -> {}", green("set"), abs.display());
            Ok(())
        }
        WallpaperAction::Default => {
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            set_by_dot_path(
                &mut val,
                "wallpaper.type",
                Value::String("default".to_string()),
            )?;
            save_settings(&path, &val)?;
            println!("{} wallpaper -> default", green("set"));
            Ok(())
        }
        WallpaperAction::None => {
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            set_by_dot_path(&mut val, "wallpaper.type", Value::String("none".to_string()))?;
            save_settings(&path, &val)?;
            println!("{} wallpaper -> none", green("set"));
            Ok(())
        }
        WallpaperAction::Random => {
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            let folder = wallpaper_folder(&val)?;
            let files = list_wallpaper_files(&folder);
            if files.is_empty() {
                return Err(format!("no wallpapers found in {}", folder.display()).into());
            }
            let current = val
                .pointer("/wallpaper/image")
                .and_then(Value::as_str)
                .unwrap_or("");
            let pool: Vec<&PathBuf> = files
                .iter()
                .filter(|p| p.to_string_lossy() != current)
                .collect();
            let pick_from = if pool.is_empty() {
                files.iter().collect::<Vec<_>>()
            } else {
                pool
            };
            let seed = Local::now().timestamp_nanos_opt().unwrap_or(0).unsigned_abs() as usize;
            let chosen = pick_from[seed % pick_from.len()];
            set_by_dot_path(&mut val, "wallpaper.type", Value::String("image".to_string()))?;
            set_by_dot_path(
                &mut val,
                "wallpaper.image",
                Value::String(chosen.to_string_lossy().into_owned()),
            )?;
            save_settings(&path, &val)?;
            println!("{} wallpaper -> {}", green("set"), chosen.display());
            Ok(())
        }
        WallpaperAction::Dim { value } => {
            if !(0.0..=0.8).contains(&value) {
                return Err("dim must be between 0.0 and 0.8".into());
            }
            let mut val = if path.is_file() {
                load_settings(&path)?
            } else {
                Value::Object(serde_json::Map::new())
            };
            let rounded = (value * 100.0).round() / 100.0;
            set_by_dot_path(
                &mut val,
                "wallpaper.dim",
                serde_json::Number::from_f64(rounded)
                    .map(Value::Number)
                    .unwrap_or(Value::from(0.25)),
            )?;
            save_settings(&path, &val)?;
            println!("{} wallpaper.dim = {rounded:.2}", green("set"));
            Ok(())
        }
    }
}
