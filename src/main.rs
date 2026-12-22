//! Hexin — command line controller for the Hexin desktop.
//!
//! Shell lifecycle & Quickshell wrapper (DankMaterialShell-style):
//!   hexin run          launch the Hexin shell (foreground or --daemon)
//!   hexin restart      restart the running Hexin shell
//!   hexin kill         stop the running Hexin shell
//!   hexin reload       reload the running shell over IPC
//!   hexin status       show shell, Quickshell, Hyprland, and theme status
//!   hexin logs         view, follow, or clear shell.log
//!   hexin qs [args..]  passthrough to `qs` targeting Hexin automatically
//!   hexin ipc [args..] list or call shell IPC endpoints
//!
//! Desktop controls:
//!   toggle, open, close, lock, notify, audio, brightness, media, dnd,
//!   notifications, gamemode, gamebar, caffeine, nightlight, screenshot,
//!   record, agent, welcome
//!
//! Config, theming & maintenance:
//!   settings, theme, wallpaper, update, materialize, doctor, backup,
//!   restore, diagnostics, snapshot, completions

mod config_cmd;
mod controls;
mod shell;
mod system;
mod util;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use config_cmd::{SettingsAction, ThemeAction, WallpaperAction};
use controls::{
    AgentAction, AudioAction, BrightnessAction, MediaAction, NotificationAction, RecordAction,
    WelcomeAction,
};
use system::SnapshotAction;
use util::{DEFAULT_BIN_SRC, DEFAULT_CONFIGS_SRC, Result};

#[derive(Parser)]
#[command(
    name = "hexin",
    version,
    about = "Hexin: The AI Powered Hyprland + Quickshell Config",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    // ── Shell lifecycle & Quickshell wrapper ─────────────────────────
    /// Launch the Hexin Quickshell desktop (foreground by default, or --daemon).
    Run {
        /// Load shell from this directory instead of ~/.config/quickshell/hexin.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Run detached in the background (logs to ~/.local/state/hexin/shell.log).
        #[arg(short, long)]
        daemon: bool,
        /// Stop any already-running Hexin shell instance first.
        #[arg(long)]
        replace: bool,
    },

    /// Restart the running Hexin shell in the background.
    Restart {
        /// Load shell from this directory instead of ~/.config/quickshell/hexin.
        #[arg(long)]
        path: Option<PathBuf>,
    },

    /// Stop the running Hexin shell.
    Kill,

    /// Reload the running Hexin shell over IPC (starts it if stopped).
    Reload {
        /// Fail instead of starting the shell when it is not running.
        #[arg(long)]
        no_start: bool,
    },

    /// Show Hexin shell, Quickshell, Hyprland, theme, and backup status.
    Status {
        /// Print machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },

    /// View, follow, or clear the Hexin shell log.
    Logs {
        /// Number of trailing lines to display.
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        /// Stream new log lines as they arrive.
        #[arg(short, long)]
        follow: bool,
        /// Truncate the log file.
        #[arg(long)]
        clear: bool,
    },

    /// Run Quickshell (`qs`) with Hexin's config selected automatically.
    #[command(disable_help_flag = true)]
    Qs {
        /// Arguments forwarded directly to `qs`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },

    /// Inspect or call Hexin shell IPC endpoints.
    Ipc {
        /// `list`, `call <target> <method> [args..]`, or `<target> <method> [args..]`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },

    // ── Desktop controls ─────────────────────────────────────────────
    /// Toggle a panel (control, launcher, spotlight, clipboard, wallpaper, keybinds, gamebar, settings, agent, ...).
    Toggle { panel: String },

    /// Open a panel or window.
    Open { panel: String },

    /// Close the currently open panel.
    Close,

    /// Lock the session using Hexin's lock screen.
    Lock,

    /// Send a desktop notification through the Hexin shell.
    Notify {
        title: String,
        body: Option<String>,
    },

    /// Control output volume and microphone mute.
    Audio {
        #[command(subcommand)]
        action: AudioAction,
    },

    /// Control screen backlight brightness.
    Brightness {
        #[command(subcommand)]
        action: BrightnessAction,
    },

    /// Control active MPRIS media playback.
    Media {
        #[command(subcommand)]
        action: MediaAction,
    },

    /// Toggle Do Not Disturb.
    Dnd,

    /// Manage notifications (DND or clear).
    Notifications {
        #[command(subcommand)]
        action: NotificationAction,
    },

    /// Toggle Game Mode.
    Gamemode,

    /// Toggle the Game Bar telemetry overlay.
    Gamebar,

    /// Toggle Caffeine (keep screen/system awake).
    Caffeine,

    /// Toggle Night Light (hyprsunset).
    Nightlight,

    /// Capture a screenshot through the Hexin shell.
    Screenshot,

    /// Control screen recording.
    Record {
        #[command(subcommand)]
        action: RecordAction,
    },

    /// Control HexinAgent from the terminal.
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },

    /// Control the first-run welcome tour.
    Welcome {
        #[command(subcommand)]
        action: WelcomeAction,
    },

    // ── Config & theming ─────────────────────────────────────────────
    /// Inspect, edit, export, import, or reset settings.json.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },

    /// List, inspect, switch, or sync Hexin theme presets.
    Theme {
        #[command(subcommand)]
        action: ThemeAction,
    },

    /// List, inspect, set, or randomize the desktop wallpaper.
    Wallpaper {
        #[command(subcommand)]
        action: WallpaperAction,
    },

    // ── System & maintenance ─────────────────────────────────────────
    /// Run a full system update (pacman, AUR and Flatpak) and refresh configs.
    Update {
        /// Print the commands instead of running them.
        #[arg(long)]
        dry_run: bool,
        /// Only show how many updates are available.
        #[arg(long)]
        check: bool,
        /// Pass --noconfirm / --noninteractive to the package managers.
        #[arg(long)]
        yes: bool,
    },

    /// Lay down the shipped configs in ~/.config.
    Materialize {
        /// Directory that mirrors ~/.config.
        #[arg(long, default_value = DEFAULT_CONFIGS_SRC)]
        src: PathBuf,
        /// Directory with helper scripts for ~/.local/bin.
        #[arg(long, default_value = DEFAULT_BIN_SRC)]
        bin_src: PathBuf,
        /// Overwrite files that already exist.
        #[arg(long)]
        force: bool,
        /// Also overwrite hexin/settings.json and hypr/hexin/settings.lua.
        #[arg(long)]
        force_settings: bool,
        /// Show what would be written without touching anything.
        #[arg(long)]
        dry_run: bool,
        /// Do not restart or reload Hyprland and the shell afterwards.
        #[arg(long)]
        no_reload: bool,
    },

    /// Check the system and the Hexin installation.
    Doctor {
        /// Print a JSON report instead of human readable lines.
        #[arg(long)]
        json: bool,
        /// Treat warnings (optional packages, inactive services) as failures.
        #[arg(long)]
        strict: bool,
    },

    /// Snapshot the current configs.
    Backup {
        /// Write the backup here instead of the timestamped default folder.
        #[arg(long)]
        dst: Option<PathBuf>,
    },

    /// Restore a backup (run `hexin backup` first).
    Restore {
        /// Restore this folder instead of the newest backup.
        #[arg(long)]
        src: Option<PathBuf>,
        /// Overwrite existing files (a safety backup is taken first).
        #[arg(long)]
        force: bool,
        /// List the available backups and exit.
        #[arg(long)]
        list: bool,
    },

    /// Print or copy the Hexin diagnostics support report.
    Diagnostics {
        /// Copy the report to the Wayland clipboard via wl-copy.
        #[arg(long)]
        copy: bool,
    },

    /// Create or list Btrfs system snapshots via `hexin-snapshot`.
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },

    /// Generate shell completion scripts (bash, zsh, fish, elvish, powershell).
    Completions { shell: Shell },
}

fn dispatch(cmd: Commands) -> Result<ExitCode> {
    match cmd {
        Commands::Run {
            path,
            daemon,
            replace,
        } => {
            shell::cmd_run(path.as_deref(), daemon, replace)?;
        }
        Commands::Restart { path } => {
            shell::cmd_restart(path.as_deref())?;
        }
        Commands::Kill => {
            shell::cmd_kill()?;
        }
        Commands::Reload { no_start } => {
            shell::cmd_reload(no_start)?;
        }
        Commands::Status { json } => {
            shell::cmd_status(json)?;
        }
        Commands::Logs {
            lines,
            follow,
            clear,
        } => {
            shell::cmd_logs(lines, follow, clear)?;
        }
        Commands::Qs { args } => {
            return shell::cmd_qs(&args);
        }
        Commands::Ipc { args } => {
            return shell::cmd_ipc(&args);
        }

        Commands::Toggle { panel } => {
            controls::cmd_panel("toggle", &panel)?;
        }
        Commands::Open { panel } => {
            controls::cmd_panel("open", &panel)?;
        }
        Commands::Close => {
            controls::cmd_close()?;
        }
        Commands::Lock => {
            controls::cmd_lock()?;
        }
        Commands::Notify { title, body } => {
            controls::cmd_notify(&title, body.as_deref())?;
        }
        Commands::Audio { action } => {
            controls::cmd_audio(action)?;
        }
        Commands::Brightness { action } => {
            controls::cmd_brightness(action)?;
        }
        Commands::Media { action } => {
            controls::cmd_media(action)?;
        }
        Commands::Dnd => {
            shell::ipc_call("notifications", "toggleDnd", &[])?;
        }
        Commands::Notifications { action } => {
            controls::cmd_notifications(action)?;
        }
        Commands::Gamemode => {
            shell::ipc_call("actions", "gameMode", &[])?;
        }
        Commands::Gamebar => {
            shell::ipc_call("actions", "gameBar", &[])?;
        }
        Commands::Caffeine => {
            shell::ipc_call("actions", "caffeine", &[])?;
        }
        Commands::Nightlight => {
            shell::ipc_call("actions", "nightLight", &[])?;
        }
        Commands::Screenshot => {
            shell::ipc_call("actions", "screenshot", &[])?;
        }
        Commands::Record { action } => {
            controls::cmd_record(action)?;
        }
        Commands::Agent { action } => {
            controls::cmd_agent(action)?;
        }
        Commands::Welcome { action } => {
            controls::cmd_welcome(action)?;
        }

        Commands::Settings { action } => {
            config_cmd::cmd_settings(action)?;
        }
        Commands::Theme { action } => {
            config_cmd::cmd_theme(action)?;
        }
        Commands::Wallpaper { action } => {
            config_cmd::cmd_wallpaper(action)?;
        }

        Commands::Update {
            dry_run,
            check,
            yes,
        } => {
            system::cmd_update(dry_run, check, yes)?;
        }
        Commands::Materialize {
            src,
            bin_src,
            force,
            force_settings,
            dry_run,
            no_reload,
        } => {
            system::cmd_materialize(&src, &bin_src, force, force_settings, dry_run, no_reload)?;
        }
        Commands::Doctor { json, strict } => {
            system::cmd_doctor(json, strict)?;
        }
        Commands::Backup { dst } => {
            system::cmd_backup(dst)?;
        }
        Commands::Restore { src, force, list } => {
            system::cmd_restore(src, force, list)?;
        }
        Commands::Diagnostics { copy } => {
            system::cmd_diagnostics(copy)?;
        }
        Commands::Snapshot { action } => {
            system::cmd_snapshot(action)?;
        }
        Commands::Completions { shell } => {
            use std::io::Write;
            let mut cmd = Cli::command();
            let mut buf = Vec::new();
            generate(shell, &mut cmd, "hexin", &mut buf);
            let _ = io::stdout().write_all(&buf);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match dispatch(Cli::parse().command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{} {error}", util::red("error:"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hexin-test-{}-{name}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_string()).collect()
    }

    #[test]
    fn json_escape_handles_control_characters() {
        assert_eq!(
            util::json_escape("a\"b\\c\nd\te"),
            "a\\\"b\\\\c\\nd\\te"
        );
        assert_eq!(util::json_escape("\u{1}"), "\\u0001");
    }

    #[test]
    fn backup_dirs_are_unique() {
        let root = scratch("unique");
        let first = system::create_backup_dir(&root).unwrap();
        let second = system::create_backup_dir(&root).unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir() && second.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn latest_backup_ignores_other_directories() {
        let root = scratch("latest");
        fs::create_dir_all(root.join("backup-2026-01-01_00-00-00")).unwrap();
        fs::create_dir_all(root.join("backup-2026-02-01_00-00-00")).unwrap();
        fs::create_dir_all(root.join("not-a-backup")).unwrap();

        let latest = system::find_latest_backup(&root).unwrap().unwrap();
        assert_eq!(latest, root.join("backup-2026-02-01_00-00-00"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_backup_root_is_not_an_error() {
        let root = scratch("missing");
        fs::remove_dir_all(&root).unwrap();
        assert!(system::find_latest_backup(&root).unwrap().is_none());
    }

    #[test]
    fn executability_requires_the_exec_bit() {
        let dir = scratch("exec");
        let file = dir.join("tool");
        fs::write(&file, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!util::is_executable_file(&file));

        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(util::is_executable_file(&file));
        assert!(!util::is_executable_file(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn protected_files_are_kept_only_when_present() {
        let root = scratch("protected");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("hexin")).unwrap();
        fs::write(src.join("hexin/settings.json"), "shipped").unwrap();

        let mode = system::CopyMode {
            force: true,
            dry_run: false,
        };
        let mut stats = system::CopyStats::default();
        system::copy_tree(
            &src,
            &src,
            &dst,
            mode,
            util::PROTECTED_FILES,
            &[],
            &mut stats,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("hexin/settings.json")).unwrap(),
            "shipped"
        );
        assert_eq!(stats.written, 1);

        fs::write(dst.join("hexin/settings.json"), "user").unwrap();
        let mut stats = system::CopyStats::default();
        system::copy_tree(
            &src,
            &src,
            &dst,
            mode,
            util::PROTECTED_FILES,
            &[],
            &mut stats,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dst.join("hexin/settings.json")).unwrap(),
            "user"
        );
        assert_eq!(stats.kept, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skipped_top_level_tree_is_left_alone() {
        let root = scratch("skip-hypr");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("hypr/hexin")).unwrap();
        fs::create_dir_all(src.join("quickshell/hexin")).unwrap();
        fs::write(src.join("hypr/hexin/80-input.lua"), "shipped").unwrap();
        fs::write(src.join("quickshell/hexin/shell.qml"), "shipped").unwrap();

        let mode = system::CopyMode {
            force: true,
            dry_run: false,
        };
        let mut stats = system::CopyStats::default();
        system::copy_tree(
            &src,
            &src,
            &dst,
            mode,
            util::PROTECTED_FILES,
            &["hypr"],
            &mut stats,
        )
        .unwrap();

        assert!(!dst.join("hypr").exists());
        assert_eq!(
            fs::read_to_string(dst.join("quickshell/hexin/shell.qml")).unwrap(),
            "shipped"
        );
        assert_eq!(stats.written, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_conf_is_moved_aside_without_clobbering() {
        let root = scratch("legacy");
        let hypr = root.join("hypr");
        fs::create_dir_all(&hypr).unwrap();
        fs::write(hypr.join("hyprland.conf"), "old").unwrap();
        fs::write(hypr.join("hyprland.conf.hexin-backup"), "older").unwrap();

        system::move_legacy_hyprland_conf(&root, false).unwrap();
        assert!(!hypr.join("hyprland.conf").exists());
        assert_eq!(
            fs::read_to_string(hypr.join("hyprland.conf.hexin-backup")).unwrap(),
            "older"
        );
        assert_eq!(
            fs::read_to_string(hypr.join("hyprland.conf.hexin-backup-1")).unwrap(),
            "old"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dry_run_does_not_move_the_legacy_conf() {
        let root = scratch("legacy-dry");
        let hypr = root.join("hypr");
        fs::create_dir_all(&hypr).unwrap();
        fs::write(hypr.join("hyprland.conf"), "old").unwrap();

        system::move_legacy_hyprland_conf(&root, true).unwrap();
        assert!(hypr.join("hyprland.conf").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_targets_detects_a_live_config() {
        let root = scratch("targets");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("hexin")).unwrap();
        fs::write(src.join("hexin/settings.json"), "{}").unwrap();

        assert!(!system::has_existing_targets(&src, &src, &dst).unwrap());
        fs::create_dir_all(dst.join("hexin")).unwrap();
        fs::write(dst.join("hexin/settings.json"), "{}").unwrap();
        assert!(system::has_existing_targets(&src, &src, &dst).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn qs_args_inject_target_like_dms() {
        let pkg = Path::new("/usr/share/hexin/configs/quickshell/hexin");
        assert_eq!(shell::build_qs_args(&s(&[]), true, pkg), s(&["-c", "hexin"]));
        assert_eq!(
            shell::build_qs_args(&s(&[]), false, pkg),
            s(&["-p", "/usr/share/hexin/configs/quickshell/hexin"])
        );
        assert_eq!(
            shell::build_qs_args(&s(&["-d"]), true, pkg),
            s(&["-c", "hexin", "-d"])
        );
        assert_eq!(
            shell::build_qs_args(&s(&["ipc", "call", "shell", "reload"]), true, pkg),
            s(&["ipc", "-c", "hexin", "call", "shell", "reload"])
        );
        assert_eq!(
            shell::build_qs_args(&s(&["kill"]), false, pkg),
            s(&["kill", "-p", "/usr/share/hexin/configs/quickshell/hexin"])
        );
        // Explicit target or standalone flags stay untouched.
        assert_eq!(
            shell::build_qs_args(&s(&["-p", "/tmp/dev"]), true, pkg),
            s(&["-p", "/tmp/dev"])
        );
        assert_eq!(
            shell::build_qs_args(&s(&["--help"]), true, pkg),
            s(&["--help"])
        );
        assert_eq!(shell::build_qs_args(&s(&["list"]), true, pkg), s(&["list"]));
    }

    #[test]
    fn ipc_args_accept_shorthand_and_explicit_call() {
        let pkg = Path::new("/usr/share/hexin/configs/quickshell/hexin");
        assert_eq!(
            shell::build_ipc_args(&s(&[]), true, pkg),
            s(&["ipc", "-c", "hexin", "show"])
        );
        assert_eq!(
            shell::build_ipc_args(&s(&["panels", "toggle", "control"]), true, pkg),
            s(&["ipc", "-c", "hexin", "call", "panels", "toggle", "control"])
        );
        assert_eq!(
            shell::build_ipc_args(&s(&["call", "audio", "up"]), false, pkg),
            s(&[
                "ipc",
                "-p",
                "/usr/share/hexin/configs/quickshell/hexin",
                "call",
                "audio",
                "up"
            ])
        );
    }

    #[test]
    fn settings_dot_path_and_value_parsing() {
        assert_eq!(config_cmd::parse_cli_value("true"), serde_json::json!(true));
        assert_eq!(config_cmd::parse_cli_value("42"), serde_json::json!(42));
        assert_eq!(config_cmd::parse_cli_value("0.75"), serde_json::json!(0.75));
        assert_eq!(
            config_cmd::parse_cli_value("islands"),
            serde_json::json!("islands")
        );

        let mut val = serde_json::json!({ "bar": { "style": "solid" } });
        assert_eq!(
            config_cmd::get_by_dot_path(&val, "bar.style"),
            Some(&serde_json::json!("solid"))
        );
        config_cmd::set_by_dot_path(&mut val, "bar.style", serde_json::json!("islands")).unwrap();
        config_cmd::set_by_dot_path(&mut val, "power.gameBoost", serde_json::json!(true)).unwrap();
        assert_eq!(
            config_cmd::get_by_dot_path(&val, "bar.style"),
            Some(&serde_json::json!("islands"))
        );
        assert_eq!(
            config_cmd::get_by_dot_path(&val, "power.gameBoost"),
            Some(&serde_json::json!(true))
        );
    }

    #[test]
    fn theme_preset_matching_handles_case_and_legacy() {
        assert_eq!(config_cmd::match_preset("tokyo night"), Some("Tokyo Night"));
        assert_eq!(config_cmd::match_preset("HEXIN"), Some("Hexin"));
        assert_eq!(config_cmd::match_preset("UnityOS"), Some("Hexin"));
        assert_eq!(config_cmd::match_preset("nonexistent"), None);
    }

    #[test]
    fn tilde_expansion_and_atomic_write() {
        let h = Path::new("/home/tester");
        assert_eq!(util::expand_tilde("~", h), PathBuf::from("/home/tester"));
        assert_eq!(
            util::expand_tilde("~/Pictures/a.png", h),
            PathBuf::from("/home/tester/Pictures/a.png")
        );
        assert_eq!(
            util::expand_tilde("/abs/path", h),
            PathBuf::from("/abs/path")
        );

        let dir = scratch("atomic");
        let target = dir.join("settings.json");
        util::atomic_write(&target, b"{\"ok\":true}\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"ok\":true}\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
