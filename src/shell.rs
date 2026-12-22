use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use crate::util::{
    Result, SHELL_CONFIG, backups_root, bin_in_path, cyan, dim, green, json_escape,
    packaged_shell_dir, red, resolve_shell_dir, settings_path, shell_log_path, user_shell_dir,
    yellow,
};

/// Known Hexin IPC endpoints (matches `shell.qml`).
pub const IPC_SPEC: &[(&str, &str)] = &[
    ("panels", "toggle <name> | open <name> | close"),
    ("settings", "toggle | open"),
    ("systemerrors", "fix <id> | refresh"),
    ("welcome", "open | close | dismiss | reset"),
    ("audio", "up | down | mute | micMute"),
    ("brightness", "up | down"),
    ("notifications", "toggleDnd | clear"),
    ("media", "playPause | next | previous"),
    (
        "shell",
        "toggle <panel> | open <panel> | close | lock | reload",
    ),
    (
        "actions",
        "notify <title> <body> | gameMode | gameBar | screenshot | caffeine | nightLight",
    ),
    (
        "hexinagent",
        "toggle | open | hide | settings | chat | newChat | ask <text> | approve <id> <bool> | stop | setKey <provider> <key> | setProvider <p> | setModel <m> | setBaseUrl <url> | testConnection | removeCustomModel <m>",
    ),
    ("recorder", "fullscreen | region | stop | toggle"),
];

/// Build the argv passed to `qs` for `hexin qs ...` (DankMaterialShell-style wrapper).
/// Keeps explicit `-c`/`--config`/`-p`/`--path` and standalone flags (`--help`, `--version`, `list`) untouched;
/// otherwise selects `-c hexin` (when installed in ~/.config) or `-p <packaged_dir>`.
pub fn build_qs_args(args: &[String], user_exists: bool, pkg_dir: &Path) -> Vec<String> {
    let has_target = args
        .iter()
        .any(|a| matches!(a.as_str(), "-c" | "--config" | "-p" | "--path"));
    if has_target {
        return args.to_vec();
    }

    let target: Vec<String> = if user_exists {
        vec!["-c".to_string(), SHELL_CONFIG.to_string()]
    } else {
        vec!["-p".to_string(), pkg_dir.to_string_lossy().into_owned()]
    };

    if args.is_empty() {
        return target;
    }

    let first = args[0].as_str();
    if matches!(
        first,
        "-h" | "--help" | "-V" | "--version" | "list" | "help" | "version"
    ) {
        return args.to_vec();
    }

    let mut out = Vec::with_capacity(args.len() + target.len());
    if matches!(first, "ipc" | "kill" | "log" | "msg") {
        out.push(args[0].clone());
        out.extend(target);
        out.extend_from_slice(&args[1..]);
    } else {
        out.extend(target);
        out.extend_from_slice(args);
    }
    out
}

/// Normalize `hexin ipc ...` args into `qs ipc -c hexin ...` (or `-p <pkg>`).
pub fn build_ipc_args(args: &[String], user_exists: bool, pkg_dir: &Path) -> Vec<String> {
    let mut out = vec!["ipc".to_string()];
    if user_exists {
        out.push("-c".to_string());
        out.push(SHELL_CONFIG.to_string());
    } else {
        out.push("-p".to_string());
        out.push(pkg_dir.to_string_lossy().into_owned());
    }

    if args.is_empty() {
        out.push("show".to_string());
        return out;
    }

    let first = args[0].as_str();
    if matches!(first, "call" | "show" | "list" | "prop" | "wait") {
        out.extend_from_slice(args);
    } else {
        out.push("call".to_string());
        out.extend_from_slice(args);
    }
    out
}

fn ensure_qs() -> Result<()> {
    if !bin_in_path("qs") {
        return Err("`qs` (quickshell) not found in PATH".into());
    }
    Ok(())
}

/// Forward an arbitrary `hexin qs ...` command directly to Quickshell.
pub fn cmd_qs(args: &[String]) -> Result<ExitCode> {
    ensure_qs()?;
    let user_exists = user_shell_dir()
        .map(|d| d.join("shell.qml").is_file())
        .unwrap_or(false);
    let pkg_dir = packaged_shell_dir();
    let final_args = build_qs_args(args, user_exists, &pkg_dir);

    let status = Command::new("qs")
        .args(&final_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("could not run `qs`: {error}"))?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

/// Run an IPC call against the Hexin shell and return stdout/exit cleanly.
pub fn ipc_call(target: &str, method: &str, extra: &[&str]) -> Result<()> {
    ensure_qs()?;
    let user_exists = user_shell_dir()
        .map(|d| d.join("shell.qml").is_file())
        .unwrap_or(false);
    let pkg_dir = packaged_shell_dir();

    let mut args = vec!["ipc".to_string()];
    if user_exists {
        args.push("-c".to_string());
        args.push(SHELL_CONFIG.to_string());
    } else {
        args.push("-p".to_string());
        args.push(pkg_dir.to_string_lossy().into_owned());
    }
    args.push("call".to_string());
    args.push(target.to_string());
    args.push(method.to_string());
    for a in extra {
        args.push((*a).to_string());
    }

    let status = Command::new("qs")
        .args(&args)
        .status()
        .map_err(|error| format!("could not run `qs ipc`: {error}"))?;
    if !status.success() {
        return Err(format!("IPC call `{target} {method}` failed ({status}); is the Hexin shell running?").into());
    }
    Ok(())
}

pub fn cmd_ipc(args: &[String]) -> Result<ExitCode> {
    if args.is_empty() || matches!(args[0].as_str(), "list" | "help") {
        println!("{}", cyan("Hexin shell IPC targets:"));
        for (target, methods) in IPC_SPEC {
            let padded = format!("{target:<15}");
            println!("  {} {methods}", green(&padded));
        }
        println!(
            "\n{}",
            dim("Usage: hexin ipc <target> <method> [args...]   (or `hexin ipc call ...`)")
        );
        if shell_running() {
            println!();
            let _ = cmd_qs(&["ipc".to_string(), "show".to_string()]);
        }
        return Ok(ExitCode::SUCCESS);
    }

    ensure_qs()?;
    let user_exists = user_shell_dir()
        .map(|d| d.join("shell.qml").is_file())
        .unwrap_or(false);
    let pkg_dir = packaged_shell_dir();
    let final_args = build_ipc_args(args, user_exists, &pkg_dir);

    let status = Command::new("qs")
        .args(&final_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("could not run `qs ipc`: {error}"))?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

/// Start the Hexin shell (foreground by default, like `dms run`, or detached with `--daemon`).
pub fn cmd_run(path: Option<&Path>, daemon: bool, replace: bool) -> Result<()> {
    ensure_qs()?;
    let (shell_dir, use_config_name) = resolve_shell_dir(path)?;

    if replace {
        kill_shell_quiet();
    } else if path.is_none() && shell_running() {
        println!("Hexin shell is already running (pass --replace to restart).");
        return Ok(());
    }

    let qs_args: Vec<String> = if use_config_name {
        vec!["-c".to_string(), SHELL_CONFIG.to_string()]
    } else {
        vec!["-p".to_string(), shell_dir.to_string_lossy().into_owned()]
    };

    if daemon {
        spawn_detached(&qs_args)?;
        println!(
            "{} Hexin shell started in background ({})",
            green("OK"),
            shell_dir.display()
        );
        return Ok(());
    }

    let log_path = shell_log_path()?;
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    println!(
        "{} Launching Hexin shell from {}…",
        green("=>"),
        shell_dir.display()
    );
    let status = Command::new("qs")
        .args(&qs_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("could not run `qs`: {error}"))?;
    if !status.success() {
        return Err(format!("`qs` exited with status {status}").into());
    }
    Ok(())
}

pub fn cmd_restart(path: Option<&Path>) -> Result<()> {
    ensure_qs()?;
    let (shell_dir, use_config_name) = resolve_shell_dir(path)?;
    kill_shell_quiet();
    let qs_args: Vec<String> = if use_config_name {
        vec!["-c".to_string(), SHELL_CONFIG.to_string()]
    } else {
        vec!["-p".to_string(), shell_dir.to_string_lossy().into_owned()]
    };
    spawn_detached(&qs_args)?;
    println!(
        "{} Restarted Hexin shell ({})",
        green("OK"),
        shell_dir.display()
    );
    Ok(())
}

pub fn cmd_kill() -> Result<()> {
    ensure_qs()?;
    let status = Command::new("qs")
        .args(["kill", "-c", SHELL_CONFIG])
        .status()
        .map_err(|error| format!("could not run `qs kill`: {error}"))?;
    if status.success() {
        println!("{} Stopped Hexin shell.", green("OK"));
    } else {
        println!("{} Hexin shell was not running.", yellow("WARN"));
    }
    Ok(())
}

pub fn cmd_reload(no_start: bool) -> Result<()> {
    if shell_reload() {
        println!("{} Reloaded Hexin shell.", green("OK"));
        return Ok(());
    }
    if no_start {
        return Err("Hexin shell is not running".into());
    }
    start_shell()?;
    println!("{} Started Hexin shell.", green("OK"));
    Ok(())
}

pub fn shell_reload() -> bool {
    Command::new("qs")
        .args(["ipc", "-c", SHELL_CONFIG, "call", "shell", "reload"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn kill_shell_quiet() {
    let _ = Command::new("qs")
        .args(["kill", "-c", SHELL_CONFIG])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn start_shell() -> Result<()> {
    kill_shell_quiet();
    let (shell_dir, use_config_name) = resolve_shell_dir(None)?;
    let qs_args: Vec<String> = if use_config_name {
        vec!["-c".to_string(), SHELL_CONFIG.to_string()]
    } else {
        vec!["-p".to_string(), shell_dir.to_string_lossy().into_owned()]
    };
    spawn_detached(&qs_args)
}

fn spawn_detached(qs_args: &[String]) -> Result<()> {
    let log_path = shell_log_path()?;
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stdout = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let stderr = stdout.try_clone()?;

    let mut command = if bin_in_path("setsid") {
        let mut c = Command::new("setsid");
        c.args(["-f", "qs"]);
        c
    } else {
        Command::new("qs")
    };
    command
        .args(qs_args)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .map_err(|error| format!("could not launch `qs`: {error}"))?;
    Ok(())
}

pub fn shell_running() -> bool {
    Command::new("qs")
        .args(["list", "--all"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(SHELL_CONFIG))
        .unwrap_or(false)
}

fn qs_version() -> String {
    Command::new("qs")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unavailable".to_string())
}

fn shell_pids() -> Vec<String> {
    Command::new("pgrep")
        .args(["-af", "qs .*-c hexin|qs .*/hexin"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_whitespace().next().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn cmd_status(json: bool) -> Result<()> {
    let running = shell_running();
    let pids = if running { shell_pids() } else { Vec::new() };
    let qs_ver = qs_version();
    let shell_dir = resolve_shell_dir(None)
        .map(|(p, _)| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "missing".to_string());
    let hypr_active = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let log_path = shell_log_path()?;
    let cfg_path = settings_path()?;
    let (preset, wall_type) = read_theme_summary(&cfg_path);
    let latest_backup = backups_root()
        .ok()
        .and_then(|r| crate::system::find_latest_backup(&r).ok().flatten())
        .map(|p| p.to_string_lossy().into_owned());

    if json {
        let pid_json: Vec<String> = pids.iter().map(|p| format!("\"{}\"", json_escape(p))).collect();
        let backup_json = latest_backup
            .as_deref()
            .map(|b| format!("\"{}\"", json_escape(b)))
            .unwrap_or_else(|| "null".to_string());
        println!(
            "{{\n  \"version\": \"{}\",\n  \"quickshell\": \"{}\",\n  \"running\": {running},\n  \"pids\": [{}],\n  \"shell_dir\": \"{}\",\n  \"hyprland_session\": {hypr_active},\n  \"preset\": \"{}\",\n  \"wallpaper_type\": \"{}\",\n  \"settings_path\": \"{}\",\n  \"log_path\": \"{}\",\n  \"latest_backup\": {backup_json}\n}}",
            json_escape(env!("CARGO_PKG_VERSION")),
            json_escape(&qs_ver),
            pid_json.join(", "),
            json_escape(&shell_dir),
            json_escape(&preset),
            json_escape(&wall_type),
            json_escape(&cfg_path.to_string_lossy()),
            json_escape(&log_path.to_string_lossy()),
        );
        return Ok(());
    }

    println!("{} {}", cyan("Hexin"), env!("CARGO_PKG_VERSION"));
    println!("  Quickshell:   {qs_ver}");
    println!(
        "  Shell:        {}{}",
        if running {
            green("running")
        } else {
            red("stopped")
        },
        if pids.is_empty() {
            String::new()
        } else {
            format!(" (pid {})", pids.join(", "))
        }
    );
    println!("  Shell dir:    {shell_dir}");
    println!(
        "  Hyprland:     {}",
        if hypr_active {
            green("active session")
        } else {
            yellow("not in session")
        }
    );
    println!("  Theme preset: {preset}");
    println!("  Wallpaper:    {wall_type}");
    println!("  Settings:     {}", cfg_path.display());
    println!("  Shell log:    {}", log_path.display());
    println!(
        "  Latest bkp:   {}",
        latest_backup.as_deref().unwrap_or("none")
    );
    Ok(())
}

fn read_theme_summary(path: &Path) -> (String, String) {
    let Ok(raw) = fs::read_to_string(path) else {
        return ("unknown".to_string(), "unknown".to_string());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return ("invalid json".to_string(), "unknown".to_string());
    };
    let preset = val
        .pointer("/appearance/preset")
        .and_then(|v| v.as_str())
        .unwrap_or("Hexin")
        .to_string();
    let wall = val
        .pointer("/wallpaper/type")
        .and_then(|v| v.as_str())
        .unwrap_or("default")
        .to_string();
    (preset, wall)
}

pub fn cmd_logs(lines: usize, follow: bool, clear: bool) -> Result<()> {
    let log_path: PathBuf = shell_log_path()?;
    if clear {
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&log_path, "")?;
        println!("{} Cleared {}", green("OK"), log_path.display());
        return Ok(());
    }

    if !log_path.is_file() {
        println!("No shell log yet at {}", log_path.display());
        return Ok(());
    }

    if follow && bin_in_path("tail") {
        let status = Command::new("tail")
            .args(["-n", &lines.to_string(), "-f"])
            .arg(&log_path)
            .status()
            .map_err(|error| format!("could not run `tail`: {error}"))?;
        if !status.success() {
            return Err(format!("`tail` exited with {status}").into());
        }
        return Ok(());
    }

    let file = fs::File::open(&log_path)?;
    let all: Vec<String> = BufReader::new(file)
        .lines()
        .map_while(|l| l.ok())
        .collect();
    let start = all.len().saturating_sub(lines);
    for line in &all[start..] {
        println!("{line}");
    }
    Ok(())
}
