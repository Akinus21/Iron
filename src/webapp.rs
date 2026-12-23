// src/webapp.rs
//! Iron as a web-app runtime: the contract between Iron (host) and
//! Ingot (the manager that creates and manages web apps).
//!
//! An installed web app is three things:
//!
//! 1. A **profile directory** (owned by Ingot, conventionally
//!    `~/.local/share/iron-webapps/<slug>/`) holding `app.toml`,
//!    the app's icon, and — once Iron has hosted it — the WebKit
//!    data/cache subdirectories Iron creates there.
//! 2. A **launcher**: `~/.local/share/applications/<app-id>.desktop`
//!    whose `Exec` invokes the host mode below.
//! 3. An **app id** of the form `org.blueak.iron.webapp.<slug>`,
//!    used consistently as the GTK application id, the `.desktop`
//!    basename, the `StartupWMClass`, and the icon name, so the
//!    shell (niri/Noctalia) groups, raises, and icons the app as
//!    its own program.
//!
//! Host-mode invocation (the contract Ingot's launchers use):
//!
//! ```text
//! iron --app-profile <profile-dir> --app-id <app-id> [--app-hidden] <start-url>
//! ```
//!
//! `--app-id` may be omitted, in which case it is derived from the
//! profile directory's name (`org.blueak.iron.webapp.<dirname>`).
//! `--app-hidden` starts the app without showing its window (used
//! by autostart entries); the host only honours it when the tray
//! is available, otherwise the window is shown — an installed app
//! must never run invisibly and unreachably.
//!
//! `app.toml` schema (written by Ingot, read by the host; every
//! field except `name`/`start_url` is optional so older or partial
//! files still load):
//!
//! ```toml
//! schema = 1
//! name = "Excalidraw"
//! start_url = "https://excalidraw.com/"
//! # Icon file, relative to the profile dir (or absolute).
//! icon = "icon.png"
//! # Closing the window hides it to the tray instead of quitting.
//! close_to_tray = false
//! # Mirror of whether an autostart entry exists (host ignores).
//! autostart = false
//! # Present as a mobile browser (mobile user agent), so the
//! # site serves its mobile UI.
//! force_mobile = false
//! ```
//!
//! The host also looks for `tray-icon.png` next to `app.toml`
//! (a small, ~128px copy of the icon) for the tray pixmap; the
//! full-size `icon` is the fallback.

use gio::prelude::ApplicationExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One installed web app, as recorded in its `app.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WebAppConfig {
    /// Schema version of the file. Currently always 1.
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Display name (window title fallback, notification app name,
    /// tray tooltip).
    pub name: String,
    /// The URL the app opens at. Ingot stores the manifest's
    /// resolved `start_url`.
    pub start_url: String,
    /// Icon file: relative to the profile dir, or absolute.
    #[serde(default)]
    pub icon: Option<String>,
    /// Hide to the system tray on window close instead of quitting.
    #[serde(default)]
    pub close_to_tray: bool,
    /// Whether Ingot has written an autostart entry for this app.
    /// Informational for the host.
    #[serde(default)]
    pub autostart: bool,
    /// Present as a mobile browser: the host sets a mobile
    /// user agent on the web view before the first load, so
    /// the site serves its mobile UI. Per-app; other apps are
    /// unaffected.
    #[serde(default)]
    pub force_mobile: bool,
}

fn default_schema() -> u32 {
    1
}

impl WebAppConfig {
    /// Load and parse `<profile_dir>/app.toml`.
    pub fn load(profile_dir: &Path) -> Result<Self, String> {
        let path = profile_dir.join("app.toml");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))
    }

    /// Resolve the configured icon path against the profile dir.
    pub fn icon_path(&self, profile_dir: &Path) -> Option<PathBuf> {
        let icon = self.icon.as_ref()?;
        let p = PathBuf::from(icon);
        if p.is_absolute() {
            Some(p)
        } else {
            Some(profile_dir.join(p))
        }
    }

    /// Best icon for the tray pixmap: the small `tray-icon.png`
    /// copy when Ingot wrote one, else the configured icon.
    pub fn tray_icon_path(&self, profile_dir: &Path) -> Option<PathBuf> {
        let small = profile_dir.join("tray-icon.png");
        if small.is_file() {
            return Some(small);
        }
        self.icon_path(profile_dir)
    }
}

/// Parsed host-mode command line.
#[derive(Debug, Clone, PartialEq)]
pub struct HostArgs {
    pub profile_dir: PathBuf,
    pub app_id: String,
    pub start_url: String,
    pub start_hidden: bool,
}

/// The app-id prefix every installed web app shares. The full id
/// is `{APP_ID_PREFIX}.<slug>`.
pub const APP_ID_PREFIX: &str = "org.blueak.iron.webapp";

/// Derive the app id for a profile directory:
/// `org.blueak.iron.webapp.<dirname>`.
pub fn app_id_for_profile(profile_dir: &Path) -> String {
    let slug = profile_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "app".to_string());
    format!("{APP_ID_PREFIX}.{slug}")
}

/// Is this argv a host-mode invocation? True when `--app-profile`
/// appears anywhere in it.
pub fn is_host_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|a| a.as_ref() == "--app-profile")
}

/// Parse host-mode arguments (argv without the program name).
/// Returns `None` when this is not a host invocation, and `Err`
/// with a message when it is one but malformed.
pub fn parse_host_args<I, S>(args: I) -> Option<Result<HostArgs, String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let argv: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    if !argv.iter().any(|a| a == "--app-profile") {
        return None;
    }
    let mut profile_dir: Option<PathBuf> = None;
    let mut app_id: Option<String> = None;
    let mut start_hidden = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--app-profile" => {
                i += 1;
                match argv.get(i) {
                    Some(v) => profile_dir = Some(PathBuf::from(v)),
                    None => return Some(Err("--app-profile needs a directory".into())),
                }
            }
            "--app-id" => {
                i += 1;
                match argv.get(i) {
                    Some(v) => app_id = Some(v.clone()),
                    None => return Some(Err("--app-id needs an id".into())),
                }
            }
            "--app-hidden" => start_hidden = true,
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    let profile_dir = match profile_dir {
        Some(d) => d,
        None => return Some(Err("--app-profile is required".into())),
    };
    // The start URL is the last positional argument; the command
    // line may carry exactly one.
    let start_url = match positional.last() {
        Some(u) => u.clone(),
        None => return Some(Err("host mode needs a start URL".into())),
    };
    let app_id = app_id.unwrap_or_else(|| app_id_for_profile(&profile_dir));
    Some(Ok(HostArgs {
        profile_dir,
        app_id,
        start_url,
        start_hidden,
    }))
}

/// The `:install-app` hand-off: open Ingot on the current page so
/// the user can install it as a web app. Ingot is spawned detached
/// (new session, no stdio) so it outlives this Iron process. The
/// user gets a desktop notification either way — success is quiet
/// (Ingot's window is the feedback); a missing `ingot` binary is
/// the one case worth interrupting for, since the command would
/// otherwise appear to do nothing.
pub fn hand_to_ingot(current_url: &str) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("ingot");
    cmd.arg(current_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            // Detach from Iron's session so closing the browser
            // (or its controlling terminal) never takes the
            // manager down with it.
            if libc_setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(_) => eprintln!("[webapp] handed {current_url} to Ingot"),
        Err(e) => {
            eprintln!("[webapp] could not spawn ingot: {e}");
            let Some(app) = gio::Application::default() else {
                return;
            };
            let notif = gio::Notification::new("Ingot is not installed");
            notif.set_body(Some(
                "The web-app manager was not found on PATH. Install it with: brew install akinus21/tap/ingot",
            ));
            notif.set_priority(gio::NotificationPriority::Normal);
            app.send_notification(Some("iron-install-app"), &notif);
        }
    }
}

// `setsid` without a new libc dependency: Iron already links libc
// transitively (glib), and the declaration is all we need.
fn libc_setsid() -> i32 {
    extern "C" {
        fn setsid() -> i32;
    }
    unsafe { setsid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn not_a_host_invocation() {
        assert!(!is_host_invocation(args(&["https://example.com"])));
        assert!(parse_host_args(args(&["https://example.com"])).is_none());
    }

    #[test]
    fn parses_full_contract() {
        let parsed = parse_host_args(args(&[
            "--app-profile",
            "/home/x/.local/share/iron-webapps/excalidraw",
            "--app-id",
            "org.blueak.iron.webapp.excalidraw",
            "https://excalidraw.com/",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(parsed.app_id, "org.blueak.iron.webapp.excalidraw");
        assert_eq!(parsed.start_url, "https://excalidraw.com/");
        assert!(!parsed.start_hidden);
    }

    #[test]
    fn derives_app_id_and_hidden_flag() {
        let parsed = parse_host_args(args(&[
            "--app-profile",
            "/data/iron-webapps/my-app",
            "--app-hidden",
            "https://example.com/app",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(parsed.app_id, "org.blueak.iron.webapp.my-app");
        assert!(parsed.start_hidden);
    }

    #[test]
    fn malformed_invocations_error() {
        assert!(parse_host_args(args(&["--app-profile"])).unwrap().is_err());
        assert!(parse_host_args(args(&["--app-profile", "/tmp/x"]))
            .unwrap()
            .is_err());
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let text = r#"
            name = "Excalidraw"
            start_url = "https://excalidraw.com/"
        "#;
        let cfg: WebAppConfig = toml::from_str(text).unwrap();
        assert_eq!(cfg.schema, 1);
        assert!(!cfg.close_to_tray);
        assert!(!cfg.autostart);
        assert!(!cfg.force_mobile);
        assert_eq!(cfg.icon, None);

        let full = WebAppConfig {
            schema: 1,
            name: "Excalidraw".into(),
            start_url: "https://excalidraw.com/".into(),
            icon: Some("icon.png".into()),
            close_to_tray: true,
            autostart: true,
            force_mobile: true,
        };
        let written = toml::to_string(&full).unwrap();
        let back: WebAppConfig = toml::from_str(&written).unwrap();
        assert_eq!(full, back);
    }

    #[test]
    fn icon_paths_resolve_against_profile() {
        let cfg: WebAppConfig =
            toml::from_str("name='X'\nstart_url='https://x.example/'\nicon='icon.png'\n").unwrap();
        let dir = Path::new("/data/iron-webapps/x");
        assert_eq!(
            cfg.icon_path(dir).unwrap(),
            PathBuf::from("/data/iron-webapps/x/icon.png")
        );
    }
}
