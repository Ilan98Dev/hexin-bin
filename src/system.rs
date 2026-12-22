use chrono::Local;
use clap::Subcommand;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::shell::{shell_reload, start_shell};
use crate::util::{
    APP, CONFIG_DIRS, DEFAULT_BIN_SRC, DEFAULT_CONFIGS_SRC, EXTRA_FILES, PROTECTED_FILES, Result,
    SHELL_CONFIG, backups_root, bin_in_path, config_root, green, home, is_executable_file,
    json_escape, red, resolve_helper, state_root, warn, yellow,
};

#[derive(Subcommand)]
pub enum SnapshotAction {
    /// Create a read-only Btrfs snapshot of / via `hexin-snapshot`.
    Create,
    /// List existing snapshots.
    List,
}

// ───────────────────────────── update ─────────────────────────────

pub fn cmd_update(dry_run: bool, check: bool, yes: bool) -> Result<()> {
    let aur = aur_helper();
    let flatpak = if bin_in_path("flatpak") {
        Some("flatpak")
    } else {
        None
    };

    if dry_run {
        let mut pacman = vec!["pacman", "-Syu"];
        if yes {
            pacman.push("--noconfirm");
        }
        println!("[dry-run] sudo {}", pacman.join(" "));

        match aur {
            Some(helper) => {
                let mut args = vec![helper, "-Sua"];
                if yes {
                    args.push("--noconfirm");
                }
                println!("[dry-run] {}", args.join(" "));
            }
            None => warn("neither `yay` nor `paru` found; skipping the AUR update"),
        }

        match flatpak {
            Some(_) => println!(
                "[dry-run] flatpak update{}",
                if yes { " --noninteractive" } else { "" }
            ),
            None => warn("Flatpak is not installed; skipping the Flatpak update"),
        }
        println!("[dry-run] hexin materialize --force (will ask before replacing ~/.config/hypr)");
        return Ok(());
    }

    if check {
        println!("Checking for updates…");
        return cmd_check_updates();
    }

    let update = (|| -> Result<()> {
        // Cache sudo credentials once so the update does not stop halfway through.
        let sudo = Command::new("sudo").arg("-v").status();
        match sudo {
            Ok(status) if status.success() => {}
            Ok(_) => return Err("sudo authentication failed".into()),
            Err(error) => return Err(format!("could not run sudo: {error}").into()),
        }

        let mut pacman = vec!["pacman", "-Syu"];
        if yes {
            pacman.push("--noconfirm");
        }
        println!("{} Updating official packages…", green("=>"));
        run_step("sudo", &pacman)?;

        println!("{} Updating AUR packages…", green("=>"));
        match aur {
            Some(helper) => {
                let mut args = vec!["-Sua"];
                if yes {
                    args.push("--noconfirm");
                }
                run_step(helper, &args)?;
            }
            None => warn("no AUR helper (`yay` or `paru`) found; skipping the AUR update"),
        }

        println!("{} Updating Flatpak packages…", green("=>"));
        match flatpak {
            Some(_) => {
                let mut args = vec!["update"];
                if yes {
                    args.push("--noninteractive");
                }
                run_step("flatpak", &args)?;
            }
            None => warn("Flatpak is not installed; skipping the Flatpak update"),
        }

        println!("{}", green("Updates complete."));
        if reboot_required() {
            println!("Reboot recommended: the running kernel no longer matches /usr/lib/modules.");
        }
        Ok(())
    })();

    println!("{} Refreshing the Hexin configs…", green("=>"));
    let refresh = cmd_materialize(
        Path::new(DEFAULT_CONFIGS_SRC),
        Path::new(DEFAULT_BIN_SRC),
        true,
        false,
        false,
        false,
    );

    update?;
    if let Err(error) = refresh {
        warn(&format!("could not refresh the Hexin configs: {error}"));
    }
    Ok(())
}

fn aur_helper() -> Option<&'static str> {
    if bin_in_path("yay") {
        Some("yay")
    } else if bin_in_path("paru") {
        Some("paru")
    } else {
        None
    }
}

fn run_step(program: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("could not run `{program}`: {error}"))?;
    if !status.success() {
        return Err(format!("`{program} {}` failed ({status})", args.join(" ")).into());
    }
    Ok(())
}

fn cmd_check_updates() -> Result<()> {
    let repo_updates = if bin_in_path("checkupdates") {
        count_command_lines("checkupdates", &[])
    } else {
        warn("`checkupdates` not found (install `pacman-contrib` for repo update counts)");
        0
    };

    let aur_updates = match aur_helper() {
        Some(helper) => count_command_lines(helper, &["-Qua"]),
        None => 0,
    };

    let flatpak_updates = if bin_in_path("flatpak") {
        count_command_lines("flatpak", &["remote-ls", "--updates"])
    } else {
        0
    };

    println!("Repo updates:    {repo_updates}");
    println!("AUR updates:     {aur_updates}");
    println!("Flatpak updates: {flatpak_updates}");
    println!(
        "Total available: {}",
        repo_updates + aur_updates + flatpak_updates
    );
    Ok(())
}

fn count_command_lines(program: &str, args: &[&str]) -> usize {
    match Command::new(program).args(args).output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count(),
        Err(_) => 0,
    }
}

fn reboot_required() -> bool {
    let Ok(output) = Command::new("uname").arg("-r").output() else {
        return false;
    };
    let running = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if running.is_empty() {
        return false;
    }
    let modules = Path::new("/usr/lib/modules");
    modules.is_dir() && !modules.join(running).is_dir()
}

// ─────────────────────────── helpers: diagnostics & snapshot ───────────────────────────

pub fn cmd_diagnostics(copy: bool) -> Result<()> {
    let helper = resolve_helper("hexin-diagnostics")
        .ok_or("`hexin-diagnostics` not found (run `hexin materialize` first)")?;
    let output = Command::new(&helper)
        .output()
        .map_err(|error| format!("could not run {}: {error}", helper.display()))?;
    if !output.status.success() {
        return Err(format!("`hexin-diagnostics` failed ({})", output.status).into());
    }
    if copy {
        if !bin_in_path("wl-copy") {
            return Err("`wl-copy` not found (install `wl-clipboard`)".into());
        }
        let mut child = Command::new("wl-copy")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|error| format!("could not run `wl-copy`: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&output.stdout)?;
        }
        let st = child.wait()?;
        if !st.success() {
            return Err(format!("`wl-copy` exited with {st}").into());
        }
        println!("{} Diagnostics report copied to clipboard.", green("OK"));
    } else {
        io::stdout().write_all(&output.stdout)?;
    }
    Ok(())
}

pub fn cmd_snapshot(action: SnapshotAction) -> Result<()> {
    let helper = resolve_helper("hexin-snapshot")
        .ok_or("`hexin-snapshot` not found (run `hexin materialize` first)")?;
    match action {
        SnapshotAction::List => {
            let status = Command::new(&helper)
                .arg("--list")
                .status()
                .map_err(|error| format!("could not run {}: {error}", helper.display()))?;
            if !status.success() {
                return Err(format!("`hexin-snapshot --list` failed ({status})").into());
            }
            Ok(())
        }
        SnapshotAction::Create => {
            let mut cmd = if bin_in_path("pkexec") && euid_is_nonzero() {
                let mut c = Command::new("pkexec");
                c.arg(&helper);
                c
            } else {
                Command::new(&helper)
            };
            let status = cmd
                .status()
                .map_err(|error| format!("could not run {}: {error}", helper.display()))?;
            if !status.success() {
                return Err(format!("`hexin-snapshot` failed ({status})").into());
            }
            Ok(())
        }
    }
}

fn euid_is_nonzero() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() != "0")
        .unwrap_or(true)
}

// ─────────────────────────── materialize ───────────────────────────

#[derive(Clone, Copy)]
pub struct CopyMode {
    pub force: bool,
    pub dry_run: bool,
}

#[derive(Default)]
pub struct CopyStats {
    pub written: usize,
    pub skipped: usize,
    pub kept: usize,
}

fn confirm_hypr_materialize(dry_run: bool) -> Result<bool> {
    if dry_run {
        println!(
            "{} ~/.config/hypr (would ask before overwriting; default: keep)",
            yellow("plan")
        );
        return Ok(false);
    }
    if !io::stdin().is_terminal() {
        println!(
            "{} ~/.config/hypr (no terminal to confirm; kept your config)",
            yellow("keep")
        );
        return Ok(false);
    }

    print!("Do you want to materialize ~/.config/hypr (your changes will be lost)? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}

pub fn cmd_materialize(
    src: &Path,
    bin_src: &Path,
    force: bool,
    force_settings: bool,
    dry_run: bool,
    no_reload: bool,
) -> Result<()> {
    if !src.is_dir() {
        return Err(format!(
            "configs directory not found: {} (pass --src, or install the `hexin` package)",
            src.display()
        )
        .into());
    }

    let home = home()?;
    let dst = config_root()?;
    let mode = CopyMode { force, dry_run };
    let protected: &[&str] = if force_settings { &[] } else { PROTECTED_FILES };

    let include_hypr = confirm_hypr_materialize(dry_run)?;
    let skip_top: &[&str] = if include_hypr { &[] } else { &["hypr"] };

    if include_hypr && src.join("hypr/hyprland.lua").is_file() {
        move_legacy_hyprland_conf(&dst, dry_run)?;
    }

    if force && !dry_run && has_existing_targets(src, src, &dst)? {
        let safety = create_backup_dir(&backups_root()?)?;
        println!(
            "Backing up the current config to {} first.",
            safety.display()
        );
        cmd_backup(Some(safety))?;
    }

    let mut stats = CopyStats::default();
    copy_tree(src, src, &dst, mode, protected, skip_top, &mut stats)?;

    let bin_dst = home.join(".local/bin");
    let (bin_written, bin_skipped) = copy_helper_scripts(bin_src, &bin_dst, mode)?;

    println!(
        "Materialized {} file(s) into {}{}{}",
        stats.written + bin_written,
        dst.display(),
        if stats.kept > 0 {
            format!(", kept {} user file(s)", stats.kept)
        } else {
            String::new()
        },
        if dry_run { " (dry run)" } else { "" }
    );
    let skipped = stats.skipped + bin_skipped;
    if skipped > 0 {
        println!("Skipped {skipped} existing file(s); pass --force to overwrite them.");
    }

    if !dry_run && stats.written + bin_written > 0 && !no_reload {
        reload_desktop();
    }
    Ok(())
}

pub fn move_legacy_hyprland_conf(config_root: &Path, dry_run: bool) -> Result<()> {
    let conf = config_root.join("hypr/hyprland.conf");
    if !conf.is_file() {
        return Ok(());
    }

    let backup = unique_sibling(&conf, "hexin-backup");
    if dry_run {
        println!(
            "{} {} -> {}",
            green("would move"),
            conf.display(),
            backup.display()
        );
        return Ok(());
    }

    fs::rename(&conf, &backup)
        .map_err(|error| format!("could not move {} aside: {error}", conf.display()))?;
    println!(
        "{} {} -> {} (Hexin uses hyprland.lua)",
        yellow("moved"),
        conf.display(),
        backup.display()
    );
    Ok(())
}

fn unique_sibling(path: &Path, suffix: &str) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("backup");
    let mut candidate = path.with_file_name(format!("{file_name}.{suffix}"));
    let mut counter = 1;
    while candidate.exists() {
        candidate = path.with_file_name(format!("{file_name}.{suffix}-{counter}"));
        counter += 1;
    }
    candidate
}

pub fn copy_tree(
    root: &Path,
    current: &Path,
    dst_base: &Path,
    mode: CopyMode,
    protected: &[&str],
    skip_top: &[&str],
    stats: &mut CopyStats,
) -> Result<()> {
    for entry in fs::read_dir(current)
        .map_err(|error| format!("could not read {}: {error}", current.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(root)?;

        if rel.components().count() == 1
            && skip_top.iter().any(|name| rel == Path::new(*name))
        {
            continue;
        }

        let target = dst_base.join(rel);
        let file_type = entry.file_type()?;

        if file_type.is_dir() {
            if !mode.dry_run {
                fs::create_dir_all(&target)
                    .map_err(|error| format!("could not create {}: {error}", target.display()))?;
            }
            copy_tree(root, &path, dst_base, mode, protected, skip_top, stats)?;
            continue;
        }

        let exists = target.symlink_metadata().is_ok();

        if exists && protected.iter().any(|name| rel == Path::new(*name)) {
            println!(
                "{} {} (kept: user settings)",
                yellow("keep"),
                target.display()
            );
            stats.kept += 1;
            continue;
        }

        if exists && !mode.force {
            println!("{} {} (already exists)", yellow("skip"), target.display());
            stats.skipped += 1;
            continue;
        }

        if mode.dry_run {
            println!("{} {}", green("would write"), target.display());
            stats.written += 1;
            continue;
        }

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }

        if file_type.is_symlink() {
            if exists {
                fs::remove_file(&target)?;
            }
            let link = fs::read_link(&path)?;
            std::os::unix::fs::symlink(link, &target)
                .map_err(|error| format!("could not link {}: {error}", target.display()))?;
        } else {
            fs::copy(&path, &target).map_err(|error| {
                format!(
                    "could not copy {} to {}: {error}",
                    path.display(),
                    target.display()
                )
            })?;
        }
        println!("{} {}", green("wrote"), target.display());
        stats.written += 1;
    }
    Ok(())
}

fn copy_helper_scripts(bin_src: &Path, dst: &Path, mode: CopyMode) -> Result<(usize, usize)> {
    if !bin_src.is_dir() {
        return Ok((0, 0));
    }

    let mut written = 0;
    let mut skipped = 0;
    for entry in fs::read_dir(bin_src)
        .map_err(|error| format!("could not read {}: {error}", bin_src.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if target.exists() && !mode.force {
            println!("{} {} (already exists)", yellow("skip"), target.display());
            skipped += 1;
            continue;
        }
        if mode.dry_run {
            println!("{} {}", green("would write"), target.display());
            written += 1;
            continue;
        }

        fs::create_dir_all(dst)?;
        fs::copy(entry.path(), &target)
            .map_err(|error| format!("could not copy {}: {error}", target.display()))?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
        println!("{} {}", green("wrote"), target.display());
        written += 1;
    }
    Ok((written, skipped))
}

pub fn has_existing_targets(root: &Path, current: &Path, dst_base: &Path) -> Result<bool> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst_base.join(path.strip_prefix(root)?);
        if entry.file_type()?.is_dir() {
            if has_existing_targets(root, &path, dst_base)? {
                return Ok(true);
            }
        } else if target.symlink_metadata().is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

// ───────────────────────────── backup & restore ─────────────────────────────

pub fn cmd_backup(dst: Option<PathBuf>) -> Result<()> {
    let home = home()?;
    let config = config_root()?;
    let backup_dir = match dst {
        Some(path) => {
            fs::create_dir_all(&path)
                .map_err(|error| format!("could not create {}: {error}", path.display()))?;
            path
        }
        None => create_backup_dir(&backups_root()?)?,
    };

    let mode = CopyMode {
        force: true,
        dry_run: false,
    };
    let mut stats = CopyStats::default();

    for name in CONFIG_DIRS {
        let source = config.join(name);
        if !source.is_dir() {
            continue;
        }
        let target = backup_dir.join(name);
        fs::create_dir_all(&target)?;
        copy_tree(&source, &source, &target, mode, &[], &[], &mut stats)?;
    }

    stats.written += backup_extra_files(&home, &backup_dir)?;
    write_manifest(&backup_dir)?;

    println!(
        "Backed up {} file(s) to {}",
        stats.written,
        backup_dir.display()
    );
    Ok(())
}

fn backup_extra_files(home: &Path, backup_dir: &Path) -> Result<usize> {
    let mut written = 0;
    for rel in EXTRA_FILES {
        let source = home.join(rel);
        if !source.is_file() {
            continue;
        }
        let target = backup_dir.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&source, &target)
            .map_err(|error| format!("could not back up {}: {error}", source.display()))?;
        println!("{} {}", green("wrote"), target.display());
        written += 1;
    }
    Ok(written)
}

fn write_manifest(dir: &Path) -> Result<()> {
    let body = format!(
        "{{\n  \"app\": \"{}\",\n  \"version\": \"{}\",\n  \"created\": \"{}\"\n}}\n",
        APP,
        env!("CARGO_PKG_VERSION"),
        Local::now().to_rfc3339()
    );
    fs::write(dir.join("manifest.json"), body)?;
    Ok(())
}

pub fn create_backup_dir(root: &Path) -> Result<PathBuf> {
    fs::create_dir_all(root)?;
    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S");
    let mut dest = root.join(format!("backup-{stamp}"));
    let mut suffix = 1;
    while dest.exists() {
        dest = root.join(format!("backup-{stamp}-{suffix}"));
        suffix += 1;
    }
    fs::create_dir_all(&dest)?;
    Ok(dest)
}

pub fn find_latest_backup(root: &Path) -> Result<Option<PathBuf>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let mut backups: Vec<PathBuf> = fs::read_dir(root)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.starts_with("backup-"))
                    .unwrap_or(false)
        })
        .collect();
    backups.sort();
    Ok(backups.pop())
}

pub fn cmd_restore(src: Option<PathBuf>, force: bool, list: bool) -> Result<()> {
    let home = home()?;
    let config = config_root()?;
    let backups = backups_root()?;

    if list {
        if !backups.is_dir() {
            println!("No backups yet in {}", backups.display());
            return Ok(());
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&backups)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        entries.sort();
        entries.reverse();

        if entries.is_empty() {
            println!("No backups yet in {}", backups.display());
        } else {
            println!("Backups in {} (newest first):", backups.display());
            for entry in entries {
                println!("  {}", entry.display());
            }
        }
        return Ok(());
    }

    let backup_dir = match src {
        Some(path) => {
            if !path.is_dir() {
                return Err(format!("backup directory not found: {}", path.display()).into());
            }
            path
        }
        None => find_latest_backup(&backups)?.ok_or_else(|| {
            format!(
                "no backups in {} (run `hexin backup` first)",
                backups.display()
            )
        })?,
    };

    if force {
        let safety = create_backup_dir(&backups)?;
        println!("Saving the current config to {} first.", safety.display());
        cmd_backup(Some(safety))?;
    }

    let mode = CopyMode {
        force,
        dry_run: false,
    };
    let mut stats = CopyStats::default();
    for name in CONFIG_DIRS {
        let source = backup_dir.join(name);
        if !source.is_dir() {
            continue;
        }
        let target = config.join(name);
        fs::create_dir_all(&target)?;
        copy_tree(&source, &source, &target, mode, &[], &[], &mut stats)?;
    }
    let (extra_written, extra_skipped) = restore_extra_files(&home, &backup_dir, mode)?;
    stats.written += extra_written;
    stats.skipped += extra_skipped;

    if stats.written == 0 && stats.skipped == 0 {
        println!("No matching configs found in {}", backup_dir.display());
    } else if stats.written == 0 {
        println!(
            "0 files written (skipped {} existing file(s); pass --force to overwrite)",
            stats.skipped
        );
    } else {
        println!(
            "Restored {} file(s) from {} (skipped {})",
            stats.written,
            backup_dir.display(),
            stats.skipped
        );
        reload_desktop();
    }
    Ok(())
}

fn restore_extra_files(home: &Path, backup_dir: &Path, mode: CopyMode) -> Result<(usize, usize)> {
    let mut written = 0;
    let mut skipped = 0;
    for rel in EXTRA_FILES {
        let source = backup_dir.join(rel);
        if !source.is_file() {
            continue;
        }
        let target = home.join(rel);
        if target.exists() && !mode.force {
            println!("{} {} (already exists)", yellow("skip"), target.display());
            skipped += 1;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&source, &target)
            .map_err(|error| format!("could not restore {}: {error}", target.display()))?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
        println!("{} {}", green("wrote"), target.display());
        written += 1;
    }
    Ok((written, skipped))
}

fn reload_desktop() {
    match Command::new("hyprctl").arg("reload").status() {
        Ok(status) if !status.success() => {
            eprintln!("Warning: `hyprctl reload` failed; is Hyprland running?");
        }
        Err(_) => eprintln!("Warning: `hyprctl` not found; skipped the Hyprland reload."),
        Ok(_) => {}
    }

    if shell_reload() {
        return;
    }
    if let Err(error) = start_shell() {
        eprintln!("Warning: could not start the Hexin shell: {error}");
    }
}

// ───────────────────────────── doctor ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

struct Finding {
    level: Level,
    message: String,
}

impl Finding {
    fn ok(message: impl Into<String>) -> Self {
        Self {
            level: Level::Ok,
            message: message.into(),
        }
    }

    fn warn(message: impl Into<String>) -> Self {
        Self {
            level: Level::Warn,
            message: message.into(),
        }
    }

    fn fail(message: impl Into<String>) -> Self {
        Self {
            level: Level::Fail,
            message: message.into(),
        }
    }
}

pub fn cmd_doctor(json: bool, strict: bool) -> Result<()> {
    let home = home()?;
    let config = config_root()?;
    let mut findings: Vec<Finding> = Vec::new();

    let required_paths = [
        config.join("hypr"),
        config.join("hypr/hyprland.lua"),
        config.join("hypr/hexin"),
        config.join("hypr/hexin/settings.lua"),
        config.join("quickshell"),
        config.join("quickshell/hexin"),
        config.join("hexin"),
        config.join("hexin/settings.json"),
        config.join("matugen/templates"),
        home.join(".local/bin/hexin-matugen-apply"),
        home.join(".local/bin/hexin-theme-sync"),
        home.join(".local/bin/hexin-snapshot"),
        home.join(".local/bin/hexin-diagnostics"),
    ];

    let optional_paths = [home.join(".local/bin/hexin-sddm-theme")];

    let required_bins = [
        "hexin",
        "hyprctl",
        "qs",
        "hypridle",
        "hyprsunset",
        "hyprpicker",
        "wl-copy",
        "wl-paste",
        "cliphist",
        "brightnessctl",
        "grim",
        "slurp",
        "pipewire",
        "wireplumber",
        "nmcli",
        "bluetoothctl",
        "notify-send",
        "kitty",
        "python",
        "lua",
    ];

    let optional_bins = [
        "matugen",
        "ydotool",
        "nautilus",
        "pavucontrol",
        "nvim",
        "gpu-screen-recorder",
        "spotify-launcher",
        "qt6ct",
        "flatpak",
        "yay",
        "paru",
        "upower",
        "git",
        "pkexec",
        "btrfs",
        "snapper",
        "checkupdates",
        "lspci",
        "cava",
    ];

    for path in required_paths {
        if path.exists() {
            findings.push(Finding::ok(format!("path exists: {}", path.display())));
        } else {
            findings.push(Finding::fail(format!("missing path: {}", path.display())));
        }
    }

    for path in optional_paths {
        if is_executable_file(&path) {
            findings.push(Finding::ok(format!("helper exists: {}", path.display())));
        } else {
            findings.push(Finding::warn(format!("optional helper missing: {}", path.display())));
        }
    }

    for bin in required_bins {
        if bin_in_path(bin) {
            findings.push(Finding::ok(format!("binary found: {bin}")));
        } else {
            findings.push(Finding::fail(format!("binary not found in PATH: {bin}")));
        }
    }

    for bin in optional_bins {
        if !bin_in_path(bin) {
            findings.push(Finding::warn(format!("optional binary not found: {bin}")));
        }
    }

    if config.is_dir() {
        for entry in fs::read_dir(&config)? {
            let path = entry?.path();
            if let Ok(meta) = path.symlink_metadata()
                && meta.file_type().is_symlink()
                && path.metadata().is_err()
            {
                findings.push(Finding::fail(format!("broken symlink: {}", path.display())));
            }
        }
    }

    findings.push(check_hyprland_config());
    findings.push(check_shell_running());
    findings.push(check_ydotool());
    findings.push(check_uinput());
    findings.push(check_input_group());
    findings.push(check_agent_settings(&home));

    let failures = findings.iter().filter(|f| f.level == Level::Fail).count();
    let warnings = findings.iter().filter(|f| f.level == Level::Warn).count();
    let healthy = failures == 0 && (!strict || warnings == 0);

    if json {
        print_json_report(&findings, failures, warnings, healthy);
    } else {
        for finding in &findings {
            let tag = match finding.level {
                Level::Ok => green("OK"),
                Level::Warn => yellow("WARN"),
                Level::Fail => red("FAIL"),
            };
            println!("[{tag}] {}", finding.message);
        }
        if healthy {
            println!("\nEverything looks healthy.");
        } else {
            println!("\n{failures} failure(s), {warnings} warning(s).");
        }
    }

    if !healthy {
        return Err(format!("found {failures} failure(s) and {warnings} warning(s)").into());
    }
    Ok(())
}

fn print_json_report(findings: &[Finding], failures: usize, warnings: usize, healthy: bool) {
    let items: Vec<String> = findings
        .iter()
        .map(|finding| {
            let level = match finding.level {
                Level::Ok => "ok",
                Level::Warn => "warn",
                Level::Fail => "fail",
            };
            format!(
                "    {{\"level\": \"{level}\", \"message\": \"{}\"}}",
                json_escape(&finding.message)
            )
        })
        .collect();

    println!(
        "{{\n  \"healthy\": {healthy},\n  \"failures\": {failures},\n  \"warnings\": {warnings},\n  \"findings\": [\n{}\n  ]\n}}",
        items.join(",\n")
    );
}

fn check_hyprland_config() -> Finding {
    match Command::new("hyprctl").arg("configerrors").output() {
        Ok(output) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let text = text.trim();
            if !output.status.success() {
                Finding::warn(format!("could not read the Hyprland config: {text}"))
            } else if text.is_empty() {
                Finding::ok("Hyprland config has no errors")
            } else {
                Finding::fail(format!("Hyprland config errors: {text}"))
            }
        }
        Err(_) => Finding::warn("`hyprctl` not found; cannot check the Hyprland config"),
    }
}

fn check_shell_running() -> Finding {
    match Command::new("qs").args(["list", "--all"]).output() {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            if text.contains(SHELL_CONFIG) {
                Finding::ok("Hexin shell is running")
            } else {
                Finding::warn("Hexin shell is not running (`hexin run -d`)")
            }
        }
        Ok(_) => Finding::warn("`qs list` failed; cannot check the shell"),
        Err(_) => Finding::warn("`qs` not found; cannot check the shell"),
    }
}

fn check_ydotool() -> Finding {
    match Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "ydotool.service"])
        .status()
    {
        Ok(status) if status.success() => Finding::ok("ydotool.service is active"),
        Ok(_) => Finding::warn("ydotool.service is not active (HexinAgent mouse control needs it)"),
        Err(_) => Finding::warn("`systemctl` not found; cannot check ydotool.service"),
    }
}

fn check_uinput() -> Finding {
    let path = Path::new("/dev/uinput");
    if !path.exists() {
        return Finding::warn("/dev/uinput is missing (load the `uinput` module)");
    }
    match OpenOptions::new().write(true).open(path) {
        Ok(_) => Finding::ok("/dev/uinput is writable"),
        Err(_) => Finding::warn("/dev/uinput is not writable (add your user to the `input` group)"),
    }
}

fn check_input_group() -> Finding {
    match Command::new("id").arg("-nG").output() {
        Ok(output) if output.status.success() => {
            let groups = String::from_utf8_lossy(&output.stdout);
            if groups.split_whitespace().any(|group| group == "input") {
                Finding::ok("user is in the `input` group")
            } else {
                Finding::warn("user is not in the `input` group (ydotool needs /dev/uinput)")
            }
        }
        _ => Finding::warn("could not read the user's groups"),
    }
}

fn check_agent_settings(home: &Path) -> Finding {
    let path = state_root()
        .unwrap_or_else(|_| home.join(".local/state"))
        .join(APP)
        .join("hexinagent/settings.json");
    if !path.is_file() {
        return Finding::warn(format!("HexinAgent settings not found: {}", path.display()));
    }
    match fs::metadata(&path) {
        Ok(meta) => {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                Finding::warn(format!(
                    "{} is mode {mode:o}; API keys should be 600",
                    path.display()
                ))
            } else {
                Finding::ok("HexinAgent settings are private (mode 600)")
            }
        }
        Err(error) => Finding::warn(format!("could not read {}: {error}", path.display())),
    }
}
