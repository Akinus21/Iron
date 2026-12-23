// src/webapp_host.rs
//! Web-app host mode: Iron as the runtime for installed web apps
//! (the contract is documented in webapp.rs; Ingot is the manager
//! that writes the launchers invoking this mode).
//!
//! One process per app, with the app's own GTK application id, so
//! the shell treats it as its own program: its own launcher
//! identity, taskbar grouping, and single-instance semantics (a
//! second launch raises the running window instead of opening a
//! duplicate). The window is chromeless — just the app's page —
//! and all of the app's WebKit state (cookies, storage, service
//! workers) lives in a WebsiteDataManager rooted inside the app's
//! profile directory, isolated from the browser and from other
//! apps.
//!
//! Desktop integration provided here:
//!
//! - Page notifications are bridged to the desktop notification
//!   daemon under the app's own name and icon, with click-to-raise
//!   (see webapp_notify.rs).
//! - With `close_to_tray` in app.toml, closing the window hides
//!   the app to a StatusNotifierItem tray entry (Show / Quit)
//!   instead of quitting; the WebView stays alive in the tray, so
//!   connections and notifications keep flowing. Quit from the
//!   tray (or Ctrl+Q) actually exits.
//! - `window.open` / `target=_blank` links open in the system
//!   default browser rather than spawning browser windows.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

use gtk4::gdk;
use gtk4::glib::object::Cast;
use gtk4::prelude::*;
use gtk4::{gio, glib};

use gio::prelude::SettingsExt as _;
use webkit6::prelude::*;
use webkit6::{NetworkSession, Settings, WebView};

use crate::webapp::{HostArgs, WebAppConfig};
use crate::webapp_notify::NotifyBridge;

/// Same UA the browser presents (see webkit_browser.rs for why).
const HOST_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

/// UA presented when app.toml sets `force_mobile`: a current
/// Android Chrome string, so the site serves its mobile UI.
/// WebKitGTK's Settings exposes no separate mobile/responsive
/// mode switch (checked against the webkit6 bindings: of its
/// setters, user-agent is the only presentation control), so
/// the UA is the whole mechanism — which is also what sites
/// like Gmail key their mobile UI off.
const MOBILE_USER_AGENT: &str =
    "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

enum TrayCmd {
    Show,
    Quit,
}

struct HostState {
    #[allow(dead_code)]
    args: HostArgs,
    #[allow(dead_code)]
    cfg: WebAppConfig,
    window: gtk4::ApplicationWindow,
    webview: WebView,
    #[allow(dead_code)]
    notify: Rc<NotifyBridge>,
    tray_handle: Option<ksni::blocking::Handle<AppTray>>,
    /// Keeps the application alive while its only window is
    /// hidden in the tray.
    _hold: Option<gio::ApplicationHoldGuard>,
    /// Kept alive so the desktop colour-scheme watches keep
    /// firing (see watch_desktop_scheme).
    _scheme_settings: Option<gio::Settings>,
    _scheme_monitor: Option<gio::FileMonitor>,
}

/// Entry point for host mode. `main` calls this when argv carries
/// `--app-profile`; it runs the app's GTK main loop and exits the
/// process with the application's exit code.
pub fn run() -> ! {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match crate::webapp::parse_host_args(argv.iter()) {
        Some(Ok(a)) => a,
        Some(Err(e)) => {
            eprintln!("iron: web-app host: {e}");
            eprintln!("usage: iron --app-profile <dir> [--app-id <id>] [--app-hidden] <start-url>");
            std::process::exit(2);
        }
        None => {
            eprintln!("iron: web-app host invoked without --app-profile");
            std::process::exit(2);
        }
    };

    // Escape a foreign service's cgroup before any window or
    // connection exists, so a restart of whatever launched us
    // (above all the shell, whose icon refresh restarts it on
    // every theme change) can never take this app down with it.
    detach_into_own_scope(&args.app_id);

    // A missing or broken app.toml must not dead-end a launcher:
    // fall back to a config derived from the arguments.
    let cfg = match WebAppConfig::load(&args.profile_dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[webapp-host] {e}; using argument-derived config");
            WebAppConfig {
                schema: 1,
                name: name_from_url(&args.start_url),
                start_url: args.start_url.clone(),
                icon: None,
                close_to_tray: false,
                autostart: false,
                force_mobile: false,
            }
        }
    };

    // HANDLES_COMMAND_LINE is load-bearing: with default flags,
    // GApplication parses argv itself and dies with "Unknown
    // option --app-profile" before activate ever fires. With the
    // flag, argv arrives via the command-line signal instead
    // (same pattern as the browser's application in main.rs).
    let app = adw::Application::new(
        Some(&args.app_id),
        gio::ApplicationFlags::HANDLES_COMMAND_LINE,
    );
    app.connect_command_line(|app, _cmdline| {
        app.activate();
        glib::ExitCode::SUCCESS
    });
    let state: Rc<RefCell<Option<HostState>>> = Rc::new(RefCell::new(None));

    let args_rc = Rc::new(args);
    let cfg_rc = Rc::new(cfg);
    app.connect_activate(move |app| {
        if let Some(st) = state.borrow().as_ref() {
            // Second launch of a running app: raise it.
            st.window.present();
            st.webview.grab_focus();
            return;
        }
        let st = build_state(app, &args_rc, &cfg_rc);
        // --app-hidden is honoured only when the tray is live;
        // otherwise the window shows (never run unreachable).
        let hidden = args_rc.start_hidden && st.tray_handle.is_some();
        if !hidden {
            st.window.present();
            st.webview.grab_focus();
        }
        *state.borrow_mut() = Some(st);
    });

    let code = app.run();
    std::process::exit(if code == glib::ExitCode::SUCCESS {
        0
    } else {
        1
    });
}

// --- cgroup self-detach ------------------------------------------
//
// A web app inherits the cgroup of whatever launched it. Launched
// from the shell's app grid, it lands inside the shell's service
// cgroup — and the shell's service is restarted on every theme
// change (its icon cache can only be invalidated by a restart;
// see Ingot's icon-refresh fix), with KillMode=control-group
// taking every cgroup member down, web apps included. Observed
// live Dec 23, 2026: Gabriel's open web apps exited at each
// recolor even though nothing about them changed.
//
// The fix: before anything else, a host that finds itself inside
// a foreign *.service cgroup asks the user manager to move it
// into its own transient scope (StartTransientUnit with PIDs —
// the same mechanism gnome-shell uses to scope launched apps).
// The scope is a sibling unit under app.slice, so no other
// service's restart, stop, or cgroup teardown can reach it. The
// app's own lifetime stays exactly what it was: it exits when
// its window/tray says so, not when its launcher's unit cycles.
//
// Hosts that are already independent stay put: their own
// autostart unit (app-<id>@autostart.service), a transient scope
// (terminal, desktop launch), or a dedicated unit naming the
// app. IRON_WEBAPP_NO_DETACH=1 opts out (debugging).
// A failed detach is logged and the app runs on in place —
// a launcher must never dead-end over bookkeeping.

/// The unified cgroup path of this process ("" when unreadable).
fn own_cgroup_path() -> String {
    let Ok(text) = std::fs::read_to_string("/proc/self/cgroup") else {
        return String::new();
    };
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("0::") {
            return path.to_string();
        }
    }
    String::new()
}

/// True when `cgroup_path` places us inside a service that is
/// not this app's own unit — i.e. a restart of that service
/// would kill us as collateral.
fn inside_foreign_service(cgroup_path: &str, app_id: &str) -> bool {
    let leaf = cgroup_path.rsplit('/').next().unwrap_or("");
    if !leaf.ends_with(".service") {
        // Already a scope (or the root): independent by
        // construction.
        return false;
    }
    if cgroup_path.contains("@autostart.service") {
        // Our own login-autostart unit.
        return false;
    }
    // A dedicated unit of our own would name the app, in dotted
    // or dashed form.
    let dashed_id = app_id.replace('.', "-");
    if leaf.contains("iron-webapp") || leaf.contains(&dashed_id) {
        return false;
    }
    true
}

/// The transient scope's unit name for this app instance.
fn own_scope_name(app_id: &str, pid: u32) -> String {
    let dashed: String = app_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{dashed}-{pid}.scope")
}

fn detach_into_own_scope(app_id: &str) {
    if std::env::var_os("IRON_WEBAPP_NO_DETACH").is_some() {
        return;
    }
    let before = own_cgroup_path();
    if !inside_foreign_service(&before, app_id) {
        return;
    }
    let scope = own_scope_name(app_id, std::process::id());
    match move_self_into_scope(&scope, app_id) {
        Ok(()) => {
            // The manager finishes the migration asynchronously
            // by a beat; poll briefly so the logged path is the
            // settled one, not the launcher's.
            let mut after = own_cgroup_path();
            for _ in 0..10 {
                if after != before {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                after = own_cgroup_path();
            }
            eprintln!(
                "[webapp-host] detached from launcher cgroup ({before}) into own scope {scope} ({after})"
            );
        }
        Err(e) => {
            eprintln!(
                "[webapp-host] could not detach into own scope ({e}); running in launcher cgroup {before}"
            );
        }
    }
}

fn move_self_into_scope(scope: &str, app_id: &str) -> Result<(), String> {
    use zbus::blocking::Connection;
    use zbus::zvariant::Value;

    let conn = Connection::session().map_err(|e| e.to_string())?;
    let props: Vec<(&str, Value)> = vec![
        (
            "Description",
            Value::from(format!("Iron web app {app_id}")),
        ),
        // Land beside the services under app.slice, never inside
        // the launching service's subtree.
        ("Slice", Value::from("app.slice")),
        ("PIDs", Value::from(vec![std::process::id()])),
    ];
    let aux: Vec<(&str, Vec<(&str, Value)>)> = Vec::new();
    conn.call_method(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        Some("org.freedesktop.systemd1.Manager"),
        "StartTransientUnit",
        &(scope, "fail", props, aux),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// --- desktop colour scheme ---------------------------------------
//
// Web apps must render in the scheme the desktop is in: sites
// key their own dark/light UI off `prefers-color-scheme`. How
// WebKitGTK (2.54, probed live Dec 23, 2026) decides that:
//
// - In a libadwaita app, the media query follows
//   AdwStyleManager's resolved scheme. Setting the style
//   manager to ForceDark / ForceLight flips
//   `matchMedia('(prefers-color-scheme: dark)')` in running
//   pages; nothing else an app can do moves it — not the
//   `color-scheme` CSS property (page- or injected-sheet), not
//   GtkSettings, and there is no WebKitSettings/WebView knob.
// - Left at its Default, the style manager takes the scheme
//   from the session appearance portal — and on Gabriel's
//   desktop that portal is stuck on "dark": the frontend and
//   both Settings backends (gnome, gtk) kept answering dark
//   minutes after the desktop flipped to light, so every web
//   app reported dark regardless of the actual desktop mode.
//
// So the host drives the style manager itself. The signal
// that tracks Noctalia's theme mode in the system world is
// Noctalia's rendered colors.json: it flips with the mode,
// the file watch on it is the live trigger, and resolution
// reads its mSurface luminance (see
// scheme_from_noctalia_file for the two-settings-stores
// finding that makes the system gsettings value unusable
// here — it sits at prefer-dark regardless of the mode).
// gsettings org.gnome.desktop.interface color-scheme is
// kept as the fallback for desktops without the file, where
// it is the standard signal.
// Alongside the style manager (which also, correctly, takes
// the host window's own chrome with it), the host injects the
// same stylesheets the browser uses
// (webkit_browser::apply_color_scheme) so the `color-scheme`
// property, `light-dark()` and form controls agree with the
// media query instead of following the stale portal default,
// and sets the WebView's own background colour, which
// follows nothing by itself (see view_background).

/// The desktop-interface GSettings, if the schema is installed.
/// (gio::Settings::new aborts the process on a missing schema,
/// so existence is checked first; a schema-less system loses
/// the gsettings signal and keeps the colors.json watch.)
fn desktop_interface_settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup("org.gnome.desktop.interface", true)?;
    Some(gio::Settings::new("org.gnome.desktop.interface"))
}

/// Map a gsettings color-scheme value to a scheme, or None
/// when it carries no explicit preference.
fn scheme_from_gsettings_value(value: &str) -> Option<&'static str> {
    match value {
        "prefer-dark" => Some("dark"),
        "prefer-light" => Some("light"),
        _ => None,
    }
}

/// Dark or light from a Noctalia surface colour: relative
/// luminance past the midpoint reads as a light theme.
fn scheme_from_surface_hex(hex: &str) -> Option<&'static str> {
    let t = hex.trim().trim_start_matches('#');
    if t.len() < 6 {
        return None;
    }
    let (Ok(r), Ok(g), Ok(b)) = (
        u8::from_str_radix(&t[0..2], 16),
        u8::from_str_radix(&t[2..4], 16),
        u8::from_str_radix(&t[4..6], 16),
    ) else {
        return None;
    };
    let luminance =
        (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0;
    Some(if luminance > 0.5 { "light" } else { "dark" })
}

/// The mSurface token of Noctalia's currently rendered
/// colors.json, if present.
fn noctalia_surface_hex() -> Option<String> {
    let path = dirs::config_dir()?.join("noctalia").join("colors.json");
    let content = std::fs::read_to_string(path).ok()?;
    let tokens: serde_json::Value = serde_json::from_str(&content).ok()?;
    tokens
        .get("mSurface")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// The desktop's current colour scheme for web apps:
/// Noctalia's rendered file where it exists (see the note
/// above), gsettings after that, light as the last resort
/// (it is WebKit's own default when nothing expresses a
/// preference).
fn desktop_color_scheme(settings: Option<&gio::Settings>) -> &'static str {
    // Noctalia's rendered file first: where it exists, it is
    // the only settings-side signal that tracks the mode (see
    // scheme_from_noctalia_file for the two-store finding).
    if let Some(scheme) = scheme_from_noctalia_file() {
        return scheme;
    }
    if let Some(settings) = settings {
        if let Some(scheme) = scheme_from_gsettings_value(&settings.string("color-scheme")) {
            return scheme;
        }
    }
    "light"
}

/// Force libadwaita's style manager to the resolved scheme.
/// This is the actuator WebKitGTK listens to for
/// `prefers-color-scheme` in an adw app (see the note above);
/// it also takes the host window's own chrome with it, which
/// is correct — the window should match the page it frames.
fn set_style_manager_scheme(scheme: &str) {
    adw::StyleManager::default().set_color_scheme(match scheme {
        "dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::ForceLight,
    });
}

/// The WebView's own background colour for a scheme. The view
/// paints this behind/around the page wherever the page leaves
/// the canvas unpainted, and it follows NOTHING by itself —
/// probed live Dec 23, 2026: a transparent page composited pure
/// white under a forced-dark style manager until the view
/// background was set explicitly (Gabriel's report: "the text
/// is following the dark mode, but the page background is
/// not"). Kept identical to the fallback stylesheet's base
/// colours in webkit_browser::apply_color_scheme so painted
/// and unpainted areas agree.
fn view_background(scheme: &str) -> gdk::RGBA {
    if scheme == "dark" {
        gdk::RGBA::new(0.102, 0.102, 0.102, 1.0) // #1a1a1a
    } else {
        gdk::RGBA::new(1.0, 1.0, 1.0, 1.0) // #ffffff
    }
}

/// Apply an already-resolved scheme whole: style manager
/// (media queries), injected stylesheets (color-scheme
/// property, light-dark(), form controls), and the WebView's
/// own background colour (the canvas the page does not paint).
fn apply_resolved_scheme(webview: &WebView, scheme: &str) {
    eprintln!("[webapp-host] desktop colour scheme: {scheme}");
    set_style_manager_scheme(scheme);
    crate::webkit_browser::apply_color_scheme(webview, scheme);
    webview.set_background_color(&view_background(scheme));
}

/// Resolve the desktop's current scheme and apply it.
fn apply_desktop_scheme(webview: &WebView, settings: Option<&gio::Settings>) {
    apply_resolved_scheme(webview, desktop_color_scheme(settings));
}

/// The scheme according to Noctalia's rendered colors.json
/// alone, read fresh from disk. This is the authoritative
/// signal on Gabriel's desktop, for a structural reason
/// (established Dec 23, 2026): the machine has TWO settings
/// stores. Homebrew's gio ships no dconf module, so
/// Homebrew-stack processes — including the `gsettings` the
/// Noctalia template engine invokes on a mode flip — read
/// and write a fallback store the system never sees. The
/// system dconf database (what the portal backends,
/// libadwaita, and this process read) kept `prefer-dark`
/// untouched through every flip of the day; its file was not
/// modified once. colors.json is written by Noctalia itself,
/// in the system world, and always renders the resolved
/// mode's variant — so where the file exists it decides, at
/// launch and on every file-watch trigger alike. (An earlier
/// build blamed dead dconf notifications; the monitor that
/// "proved" it was watching a store that never changed.)
fn scheme_from_noctalia_file() -> Option<&'static str> {
    scheme_from_surface_hex(&noctalia_surface_hex()?)
}

/// Re-apply the desktop scheme to `webview` whenever it moves:
/// gsettings changes (Noctalia's templates rewriting the key
/// on a mode flip) and colors.json being re-rendered (the same
/// watch pattern as the browser's ThemeManager, noctalia.rs).
/// Returns the file monitor, which the caller must keep alive
/// for the watch to keep firing; the settings handle is kept
/// alive by the caller the same way.
fn watch_desktop_scheme(
    webview: &WebView,
    settings: Option<gio::Settings>,
) -> Option<gio::FileMonitor> {
    if let Some(settings) = &settings {
        let view = webview.clone();
        settings.connect_changed(Some("color-scheme"), move |settings, _key| {
            apply_desktop_scheme(&view, Some(settings));
        });
    }

    let noctalia_dir = dirs::config_dir()?.join("noctalia");
    if !noctalia_dir.exists() {
        return None;
    }
    let monitor = gio::File::for_path(&noctalia_dir)
        .monitor_directory(
            gio::FileMonitorFlags::NONE,
            None::<&gio::Cancellable>,
        )
        .ok()?;
    let view = webview.clone();
    monitor.connect_changed(move |_monitor, child, other, _event| {
        let is_colors_json = |file: &gio::File| {
            file.path()
                .and_then(|p| p.file_name().map(|n| n == "colors.json"))
                .unwrap_or(false)
        };
        if is_colors_json(child) || other.map(is_colors_json).unwrap_or(false) {
            // Resolve from the file that just changed (see
            // scheme_from_noctalia_file); the settings chain
            // is only the fallback for an unparseable file.
            match scheme_from_noctalia_file() {
                Some(scheme) => apply_resolved_scheme(&view, scheme),
                None => apply_desktop_scheme(&view, settings.as_ref()),
            }
        }
    });
    Some(monitor)
}

fn name_from_url(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| "Web App".to_string())
}

fn build_state(app: &adw::Application, args: &HostArgs, cfg: &WebAppConfig) -> HostState {
    let profile_dir: PathBuf = args.profile_dir.clone();
    let data_dir = profile_dir.join("webkit-data");
    let cache_dir = profile_dir.join("webkit-cache");
    let _ = std::fs::create_dir_all(&data_dir);
    let _ = std::fs::create_dir_all(&cache_dir);

    let session = NetworkSession::new(data_dir.to_str(), cache_dir.to_str());
    // Persistent (SQLite) cookies, same reasoning as session.rs:
    // without this opt-in, cookies may live in memory only and the
    // app would forget its logins on exit.
    if let Some(cookie_manager) = session.cookie_manager() {
        cookie_manager.set_persistent_storage(
            data_dir
                .join("cookies.sqlite")
                .to_str()
                .unwrap_or("cookies.sqlite"),
            webkit6::CookiePersistentStorage::Sqlite,
        );
    }

    // The host needs its OWN WebContext, not the shared default:
    // the context's initialize-notification-permissions signal
    // fires only for its first web process, and the default
    // context's was consumed by the main browser long ago
    // (verified in the field: on the shared context every
    // notification permission request is silently denied and no
    // permission-request signal ever reaches the host). In the
    // handler, the app's own start origin is pre-allowed: the
    // user installed this app deliberately, so its notifications
    // are granted from the start and pages see
    // Notification.permission == "granted" without a prompt.
    let context = webkit6::WebContext::new();
    {
        let start_origin = url::Url::parse(&cfg.start_url).ok().map(|u| {
            webkit6::SecurityOrigin::new(
                u.scheme(),
                u.host_str().unwrap_or_default(),
                u.port_or_known_default().unwrap_or(0),
            )
        });
        context.connect_initialize_notification_permissions(move |ctx| {
            match &start_origin {
                Some(origin) => {
                    ctx.initialize_notification_permissions(&[origin], &[]);
                }
                None => {
                    ctx.initialize_notification_permissions(&[], &[]);
                }
            }
        });
    }

    // Desktop colour scheme, part one: the style manager is
    // set before the WebView exists, so the very first page
    // already evaluates prefers-color-scheme against the
    // desktop's scheme (see the scheme note at
    // desktop_color_scheme below).
    let scheme_settings = desktop_interface_settings();
    set_style_manager_scheme(desktop_color_scheme(scheme_settings.as_ref()));

    let settings = Settings::new();
    // Per-app presentation: force_mobile apps get the mobile
    // UA, everyone else the desktop UA. Set before the view
    // is built and before the first load (below), so the very
    // first request already carries it; the settings live on
    // this app's own WebView, so apps never affect each other.
    settings.set_user_agent(Some(if cfg.force_mobile {
        MOBILE_USER_AGENT
    } else {
        HOST_USER_AGENT
    }));
    let webview = WebView::builder()
        .network_session(&session)
        .web_context(&context)
        .settings(&settings)
        .build();
    webview.set_hexpand(true);
    webview.set_vexpand(true);

    // Desktop colour scheme, part two: stylesheets and the
    // view background, in place before the first load (further
    // below), then kept current live by the watches.
    apply_desktop_scheme(&webview, scheme_settings.as_ref());
    let scheme_monitor = watch_desktop_scheme(&webview, scheme_settings.clone());

    let window = gtk4::ApplicationWindow::new(app);
    window.set_title(Some(&cfg.name));
    window.set_default_size(1100, 750);
    window.set_child(Some(&webview));

    // --- notification bridge ------------------------------------
    let window_for_raise = window.clone();
    let notify = NotifyBridge::new(
        cfg.name.clone(),
        args.app_id.clone(),
        Rc::new(move || {
            window_for_raise.present();
        }),
    );
    notify.start();
    {
        let notify = notify.clone();
        webview.connect_show_notification(move |_, notification| notify.show(notification));
    }

    // Other origins (anything the app navigates to beyond its
    // start origin) reach this handler once the context is
    // initialized: notification requests are granted for an
    // installed app; everything else keeps the default policy.
    webview.connect_permission_request(|_, request| {
        // Match on the runtime type name as well as the typed
        // downcast: the request object is created by the system
        // WebKit, whose registered class must be recognized even
        // if the binding's wrapper differs.
        let type_name = request.type_().name();
        let is_notification = request
            .downcast_ref::<webkit6::NotificationPermissionRequest>()
            .is_some()
            || type_name.contains("Notification");
        eprintln!("[webapp-host] permission request: {type_name} (notification: {is_notification})");
        if is_notification {
            request.allow();
            return true;
        }
        false
    });

    // window.open / target=_blank: hand off to the default browser
    // instead of opening another app window.
    webview.connect_create(|_, nav_action| {
        if let Some(request) = nav_action.request() {
            if let Some(uri) = request.uri() {
                let _ = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>);
            }
        }
        None
    });

    // Window title follows the page title, as native apps' do;
    // an empty title falls back to the app name.
    {
        let window = window.clone();
        let app_name = cfg.name.clone();
        webview.connect_title_notify(move |view| {
            let title = view
                .title()
                .map(|t| t.to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| app_name.clone());
            window.set_title(Some(&title));
        });
    }

    // --- tray ----------------------------------------------------
    let (tray_tx, tray_rx): (Sender<TrayCmd>, Receiver<TrayCmd>) = channel();
    let mut tray_handle = None;
    let mut hold = None;
    if cfg.close_to_tray {
        let tray = AppTray {
            name: cfg.name.clone(),
            app_id: args.app_id.clone(),
            icon_path: cfg.tray_icon_path(&profile_dir),
            tx: tray_tx.clone(),
        };
        use ksni::blocking::TrayMethods;
        match tray.spawn() {
            Ok(handle) => {
                tray_handle = Some(handle);
                hold = Some(app.hold());
            }
            Err(e) => {
                // No watcher (or no bus): tray mode cannot work,
                // so the app degrades to a normal window whose
                // close quits — never an unreachable hidden app.
                eprintln!("[webapp-host] tray unavailable ({e}); close will quit");
            }
        }
    }
    let tray_ok = tray_handle.is_some();

    // Closing the window: hide to tray when tray mode is live,
    // otherwise let the close proceed (last window gone -> exit).
    window.connect_close_request(move |win| {
        if tray_ok {
            win.set_visible(false);
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });

    // Drain tray commands on the GTK thread.
    {
        let window = window.clone();
        let webview = webview.clone();
        let app = app.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
            while let Ok(cmd) = tray_rx.try_recv() {
                match cmd {
                    TrayCmd::Show => {
                        window.present();
                        webview.grab_focus();
                    }
                    TrayCmd::Quit => {
                        app.quit();
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    install_app_keys(&window, &webview, app);

    webview.load_uri(&args.start_url);

    HostState {
        args: args.clone(),
        cfg: cfg.clone(),
        window,
        webview,
        notify,
        tray_handle,
        _hold: hold,
        _scheme_settings: scheme_settings,
        _scheme_monitor: scheme_monitor,
    }
}

fn install_app_keys(window: &gtk4::ApplicationWindow, webview: &WebView, app: &adw::Application) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let webview = webview.clone();
    let app = app.clone();
    let window_for_keys = window.clone();
    keys.connect_key_pressed(move |_, keyval, _code, state| {
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = state.contains(gdk::ModifierType::ALT_MASK);
        match keyval {
            gdk::Key::F5 => {
                webview.reload();
            }
            gdk::Key::r | gdk::Key::R if ctrl => {
                webview.reload();
            }
            gdk::Key::Left if alt => {
                webview.go_back();
            }
            gdk::Key::Right if alt => {
                webview.go_forward();
            }
            gdk::Key::w | gdk::Key::W if ctrl => {
                // Same path as the window-manager close button, so
                // tray mode applies identically.
                window_for_keys.close();
            }
            gdk::Key::q | gdk::Key::Q if ctrl => {
                app.quit();
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
}

// --- StatusNotifierItem tray -------------------------------------

struct AppTray {
    name: String,
    app_id: String,
    icon_path: Option<PathBuf>,
    tx: Sender<TrayCmd>,
}

impl ksni::Tray for AppTray {
    fn id(&self) -> String {
        self.app_id.clone()
    }

    fn title(&self) -> String {
        self.name.clone()
    }

    fn icon_name(&self) -> String {
        // Ingot installs the app's icon under this exact name.
        self.app_id.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // Fallback for shells that don't resolve theme icons:
        // ship the profile's icon as a raw pixmap.
        let Some(path) = self.icon_path.as_ref() else {
            return Vec::new();
        };
        load_icon_pixmap(path).into_iter().collect()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayCmd::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: format!("Show {}", self.name),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayCmd::Show);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Separator,
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "Quit".to_string(),
                activate: Box::new(|tray: &mut Self| {
                    let _ = tray.tx.send(TrayCmd::Quit);
                }),
                ..Default::default()
            }),
        ]
    }
}

/// Decode an icon file to the ARGB32 pixmap the SNI spec wants.
/// Goes through GdkPixbuf rather than GdkTexture: pixbuf pixels
/// are straight (non-premultiplied) RGBA — exactly what the SNI
/// spec wants after reordering — and the pixbuf API carries none
/// of the gdk4 version-feature gates the pinned gtk4 leaves off.
fn load_icon_pixmap(path: &std::path::Path) -> Option<ksni::Icon> {
    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let (w, h) = (pixbuf.width(), pixbuf.height());
    if w <= 0 || h <= 0 {
        return None;
    }
    let channels = pixbuf.n_channels() as usize;
    if channels < 3 {
        return None;
    }
    let rowstride = pixbuf.rowstride() as usize;
    // SAFETY: this pixbuf is locally owned and no other reference
    // to its pixel data exists; the slice is only read, and only
    // until the copy below is done.
    let pixels = unsafe { pixbuf.pixels() };
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        let row_start = y * rowstride;
        let row = &pixels[row_start..row_start + w as usize * channels];
        for px in row.chunks_exact(channels) {
            let a = if channels >= 4 { px[3] } else { 255 };
            data.extend_from_slice(&[a, px[0], px[1], px[2]]);
        }
    }
    Some(ksni::Icon {
        width: w,
        height: h,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsettings_explicit_preferences_map() {
        assert_eq!(scheme_from_gsettings_value("prefer-dark"), Some("dark"));
        assert_eq!(scheme_from_gsettings_value("prefer-light"), Some("light"));
    }

    #[test]
    fn gsettings_default_carries_no_preference() {
        assert_eq!(scheme_from_gsettings_value("default"), None);
        assert_eq!(scheme_from_gsettings_value(""), None);
        assert_eq!(scheme_from_gsettings_value("nonsense"), None);
    }

    #[test]
    fn surface_hex_dark_and_light() {
        // Purple Haze's two rendered surfaces (field values).
        assert_eq!(scheme_from_surface_hex("#000000"), Some("dark"));
        assert_eq!(scheme_from_surface_hex("#0b070d"), Some("dark"));
        assert_eq!(scheme_from_surface_hex("#fffaf3"), Some("light"));
        assert_eq!(scheme_from_surface_hex("#f4f0fa"), Some("light"));
    }

    #[test]
    fn surface_hex_rejects_garbage() {
        assert_eq!(scheme_from_surface_hex(""), None);
        assert_eq!(scheme_from_surface_hex("#12"), None);
        assert_eq!(scheme_from_surface_hex("not-a-colour"), None);
    }

    #[test]
    fn view_background_matches_fallback_bases() {
        // #1a1a1a / #ffffff — the base colours the fallback
        // stylesheet in webkit_browser::apply_color_scheme uses.
        let dark = view_background("dark");
        assert!((dark.red() - 0.102).abs() < 0.001);
        assert!((dark.alpha() - 1.0).abs() < f32::EPSILON);
        let light = view_background("light");
        assert!((light.red() - 1.0).abs() < f32::EPSILON);
        assert!((light.blue() - 1.0).abs() < f32::EPSILON);
        // Anything not "dark" is light, as everywhere else here.
        assert_eq!(view_background("sepia"), light);
    }

    #[test]
    fn shell_service_cgroup_is_foreign() {
        // Launched from the shell's app grid: inside the shell's
        // service cgroup, which a shell restart tears down.
        assert!(inside_foreign_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/noctalia.service",
            "org.blueak.iron.webapp.gmail"
        ));
    }

    #[test]
    fn other_services_are_foreign_too() {
        // The detach must not be a noctalia special case: any
        // launcher service (here the desktop test harness) is
        // foreign to the app.
        assert!(inside_foreign_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/sh.brew.flux.service",
            "org.blueak.iron.webapp.gmail"
        ));
    }

    #[test]
    fn own_autostart_unit_is_not_foreign() {
        assert!(!inside_foreign_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.blueak.iron.webapp.gmail@autostart.service",
            "org.blueak.iron.webapp.gmail"
        ));
    }

    #[test]
    fn own_scope_is_not_foreign() {
        // A desktop-launched instance already sits in its own
        // transient scope.
        assert!(!inside_foreign_service(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.blueak.iron.webapp.gmail-2521.scope",
            "org.blueak.iron.webapp.gmail"
        ));
        // And a terminal's session scope likewise.
        assert!(!inside_foreign_service(
            "/user.slice/user-1000.slice/user@1000.service/session.slice/session-3.scope",
            "org.blueak.iron.webapp.gmail"
        ));
    }

    #[test]
    fn root_and_garbage_are_not_foreign() {
        assert!(!inside_foreign_service("/", "org.blueak.iron.webapp.gmail"));
        assert!(!inside_foreign_service("", "org.blueak.iron.webapp.gmail"));
    }

    #[test]
    fn scope_name_is_a_valid_unit_name() {
        assert_eq!(
            own_scope_name("org.blueak.iron.webapp.gmail", 42),
            "org-blueak-iron-webapp-gmail-42.scope"
        );
    }
}
