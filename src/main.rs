#![allow(dead_code, unused_imports)]
pub mod autofill;
pub mod autofill_ui;
pub mod bookmarks;
pub mod cac;
#[cfg(feature = "cef")]
pub mod cef_browser;
pub mod chromium;
pub mod command;
pub mod compat;
pub mod config;
pub mod download;
pub mod engine;
pub mod engine_domains;
pub mod favicon;
pub mod find;
pub mod fuzzy;
pub mod gamepad;
pub mod hints;
pub mod history;
pub mod host;
pub mod input_mode;
pub mod linkding;
pub mod noctalia;
pub mod open_resolve;
pub mod overlay_marker;
pub mod overlay_nav;
pub mod portal;
pub mod recolor;
pub mod search;
pub mod webapp;
pub mod webapp_host;
pub mod webapp_notify;
pub mod webkit_browser;
pub mod welcome;
pub mod session;
pub mod settings;

use bookmarks::BookmarkManager;
use command::CommandInput;
use config::Config;
use download::DownloadManager;
use find::FindOverlay;
use hints::HintManager;
use history::HistoryManager;
use noctalia::ThemeManager;
use session::SessionManager;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::{
    Align, Box as GtkBox, CssProvider, Entry, EventControllerKey, gdk, Label, ListBox,
    ListBoxRow, Orientation, Overlay, ProgressBar, ScrolledWindow, SelectionMode, STYLE_PROVIDER_PRIORITY_APPLICATION,
};
use gtk4::prelude::{WidgetExt, GtkWindowExt};

fn main() {
    // MUST run before anything else touches argv, GTK, or WebKit. CEF
    // re-execs this same binary as its renderer/GPU/zygote helper
    // processes; when this invocation IS one of those, execute_process
    // returns immediately and we must exit without building any GTK
    // state at all — building an adw::Application in a CEF helper
    // process is undefined territory, not just wasted work.
    #[cfg(feature = "cef")]
    if let Some(code) = cef_browser::cef_pre_gtk_init() {
        std::process::exit(code);
    }

    // `--version` / `-V`: print and exit before any GTK/WebKit state
    // exists. Anything that probes Iron's version must get an instant,
    // side-effect-free answer — niello-init's login pass ran
    // `iron --version` on 2026-12-07, the probe launched the full
    // browser instead, and the hung process wedged the whole session
    // startup behind it.
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("Iron {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    // A previous Iron process may have died with an overlay
    // open; its OSK-suppression markers (overlay_marker) must
    // not leak into this run.
    overlay_marker::clear_all();

    // File choosers must follow the system configuration. A desktop
    // can route xdg-desktop-portal's FileChooser interface to a
    // specific backend (Niello routes it to Patina's tag-based
    // picker), and that backend is what "the system default file
    // picker" means — GTK's built-in chooser widget silently bypasses
    // it. GtkFileChooserNative (used by the choosers in
    // webkit_browser.rs and download.rs) only talks to the portal when
    // the process is sandboxed or GTK_USE_PORTAL=1 is in the
    // environment, so set it here — in-process, before GTK
    // initializes, and only when the environment hasn't already made
    // an explicit choice — so the portal is reached no matter how
    // Iron was launched: launcher, terminal, or autostart. Where no
    // portal exists, the native dialog falls back to GTK's widget.
    if std::env::var_os("GTK_USE_PORTAL").is_none() {
        std::env::set_var("GTK_USE_PORTAL", "1");
    }

    // Web-app host mode (see webapp.rs): when a launcher Ingot
    // wrote invokes `iron --app-profile …`, this process is one
    // installed web app, not the browser. Dispatch before any
    // browser state exists; host mode runs its own application
    // under the app's own application id and never returns.
    if crate::webapp::is_host_invocation(std::env::args().skip(1)) {
        crate::webapp_host::run();
    }

    let app = adw::Application::new(
        Some("org.blueak.iron"),
        gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE,
    );

    app.connect_command_line(|app, _cmdline| {
        app.activate();
        glib::ExitCode::SUCCESS
    });

    app.connect_activate(move |app| {
        let cfg = Rc::new(RefCell::new(Config::load()));
        let session_mgr = session::build_session_mgr();
        let history_mgr = Rc::new(RefCell::new(HistoryManager::new()));
        let bookmark_mgr = Rc::new(RefCell::new(BookmarkManager::new()));
        // Startup Linkding sync (background thread; a no-op unless
        // an instance is configured — see linkding::spawn_sync).
        {
            let cfg_ref = cfg.borrow();
            linkding::spawn_sync(&cfg_ref.linkding_url, &cfg_ref.linkding_token);
        }
        let args: Vec<String> = std::env::args().collect();
        let urls: Vec<&str> = args.iter()
            .skip(1)
            .map(|s| s.as_str())
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .collect();

        if urls.is_empty() {
            let _win = build_window(app, cfg.clone(), session_mgr.clone(), history_mgr.clone(), bookmark_mgr.clone(), None);
        } else {
            for url in urls {
                let _win = build_window(app, cfg.clone(), session_mgr.clone(), history_mgr.clone(), bookmark_mgr.clone(), Some(url));
            }
        }
    });

    app.connect_open(|app, files, _hint| {
        let cfg = Rc::new(RefCell::new(Config::load()));
        let session_mgr = session::build_session_mgr();
        let history_mgr = Rc::new(RefCell::new(HistoryManager::new()));
        let bookmark_mgr = Rc::new(RefCell::new(BookmarkManager::new()));
        {
            let cfg_ref = cfg.borrow();
            linkding::spawn_sync(&cfg_ref.linkding_url, &cfg_ref.linkding_token);
        }
        for file in files {
            let uri = file.uri();
            let _win = build_window(app, cfg.clone(), session_mgr.clone(), history_mgr.clone(), bookmark_mgr.clone(), Some(&uri));
        }
    });

    let open_folder_action = gio::SimpleAction::new("open-folder", Some(&glib::VariantTy::STRING));
    open_folder_action.connect_activate(move |_action, param| {
        if let Some(variant) = param {
            if let Some(folder) = variant.str() {
                let _ = std::process::Command::new("xdg-open")
                    .arg(folder)
                    .spawn();
            }
        }
    });
    app.add_action(&open_folder_action);

    app.run();

    #[cfg(feature = "cef")]
    cef_browser::cef_shutdown();
}

const ALL_COMMANDS: [(&str, &str); 33] = [
    ("duplicate", "Duplicate current window"),
    ("copy-address", "Copy current page URL"),
    ("downloads", "Show recent downloads"),
    ("find", "Find text in page"),
    ("open", "Open a URL, site name, or search (smart resolution)"),
    ("new-window-open", "Open URL in new window"),
    ("search", "Search using default engine"),
    ("search-add", "Add a search engine"),
    ("search-del", "Remove a search engine"),
    ("back", "Go back in history"),
    ("forward", "Go forward in history"),
    ("reload", "Reload the page"),
    ("settings", "Open keybinding editor"),
    ("default-browser", "Set as default browser"),
    ("cac-status", "Check smart-card readiness"),
    ("clear-site-data", "Clear all site data"),
    ("clear-cookies", "Clear cookies only"),
    ("reload-theme", "Reload Noctalia theme manually"),
    ("compat-add", "Add domain to external-browser compat list"),
    ("compat-del", "Remove domain from compat list"),
    ("compat-list", "Show all compat domains"),
    ("open-external", "Open URL in system browser now"),
    ("chromium-add", "Add domain to Chromium-engine list"),
    ("chromium-del", "Remove domain from Chromium-engine list"),
    ("chromium-list", "Show all Chromium-engine domains"),
    ("open-chromium", "Open URL (or current page) in Chromium now"),
    ("bookmark-add", "Bookmark current page (or given URL)"),
    ("bookmark-del", "Remove a bookmark by URL"),
    ("bookmarks", "List bookmarks"),
    ("wifi-login", "Open the Wi-Fi captive-portal login page (hotel Wi-Fi)"),
    ("install-app", "Install this page as a web app (opens Ingot)"),
    ("login", "Fill a 1Password login on this page (Ctrl+backslash)"),
    ("totp", "Fill a 1Password one-time code on this page"),
];

/// Opens the settings overlay and records it in `settings_overlay`
/// so the window-level Escape handler can close it and return focus
/// to the page. Shared by the `:settings` command and the `settings`
/// keybinding action — the keybinding path did not exist before (the
/// dispatch match had no "settings" arm and fell through to the
/// page), so a binding with that action silently did nothing.
/// Re-invoking while settings is already open just refocuses it
/// instead of stacking a second overlay.
fn open_settings(
    overlay: &Overlay,
    cfg: Rc<RefCell<Config>>,
    browser: &crate::engine::Browser,
    settings_overlay: &Rc<RefCell<Option<settings::SettingsOverlay>>>,
) {
    if let Some(existing) = settings_overlay.borrow().as_ref() {
        existing.root.grab_focus();
        return;
    }
    let settings_box = settings::show_settings_overlay(overlay, cfg, browser.as_webkit());
    // The settings overlay's own key handling (gamepad Back in
    // row navigation) closes through this callback, which owns
    // the bookkeeping only the caller has: dropping the tracked
    // overlay and returning focus to the page.
    let close: Rc<dyn Fn()> = {
        let settings_overlay = settings_overlay.clone();
        let browser = browser.clone();
        Rc::new(move || {
            if let Some(ov) = settings_overlay.borrow_mut().take() {
                ov.root.unparent();
                crate::overlay_marker::release("settings");
            }
            browser.grab_focus();
        })
    };
    settings_box.nav.borrow_mut().set_close(close);
    let root = settings_box.root.clone();
    *settings_overlay.borrow_mut() = Some(settings_box);
    root.grab_focus();
}

#[derive(Clone, Copy, PartialEq)]
enum OverlaySection { Command, History }

struct OverlayState {
    selected_cmd: i32,
    selected_hist: i32,
    active: OverlaySection,
    cmd_navigated: bool,
    hist_navigated: bool,
    /// Bookmarks surface mode (the `bookmarks` command): the
    /// middle column lists bookmarks alone instead of the
    /// merged open candidates. Set by the Bookmarks command's
    /// execution; cleared by the changed handler as soon as
    /// the entry leaves a URL command's argument (typing a
    /// different command ends the mode). The state is rebuilt
    /// on every palette open, so closing the palette clears
    /// it too.
    bookmarks_only: bool,
}

/// Interval between continuous-scroll steps while a page-scroll key
/// is held.
const PAGE_SCROLL_TICK_MS: u32 = 16;
/// How long a page-scroll key must be held before the continuous
/// phase starts. Roughly the standard key-repeat delay, so a tap
/// never turns into a runaway scroll.
const PAGE_SCROLL_HOLD_DELAY_MS: u32 = 350;

/// JS preamble shared by every scroll action: (re)installs
/// `window.__ironResolveScrollTarget`, which finds the element that
/// actually scrolls on the current page.
///
/// Scrolling the window is not enough: app-style pages (mail, chat,
/// dashboards) lay out as a fixed shell that scrolls an inner panel
/// instead, so `window.scrollBy` is a no-op there and the consumed
/// keypress leaves the page unmoved. Resolution order: the document
/// scroller when it can really scroll; else the nearest scrollable
/// ancestor of the focused element; else the largest scrollable
/// element from a bounded scan; else the document scroller as a
/// last resort.
const SCROLL_RESOLVE_JS: &str = r#"
window.__ironResolveScrollTarget = function () {
    function canScroll(el) {
        return !!el && el.scrollHeight > el.clientHeight;
    }
    function overflowScrollable(el) {
        var oy = window.getComputedStyle(el).overflowY;
        return oy === 'auto' || oy === 'scroll' || oy === 'overlay';
    }
    var docScroller = document.scrollingElement || document.documentElement;
    if (canScroll(docScroller)) {
        return docScroller;
    }
    var el = document.activeElement;
    while (el && el !== document.documentElement) {
        if (canScroll(el) && overflowScrollable(el)) {
            return el;
        }
        el = el.parentElement;
    }
    var best = null;
    var bestHeight = 0;
    var all = document.querySelectorAll('body, body *');
    var limit = Math.min(all.length, 500);
    for (var i = 0; i < limit; i++) {
        var cand = all[i];
        if (canScroll(cand) && overflowScrollable(cand) && cand.clientHeight > bestHeight) {
            best = cand;
            bestHeight = cand.clientHeight;
        }
    }
    return best || docScroller;
};
"#;

/// Builds a complete scroll-action script: the shared resolver
/// preamble plus one action body.
fn scroll_script(action: &str) -> String {
    let mut script = String::with_capacity(SCROLL_RESOLVE_JS.len() + action.len());
    script.push_str(SCROLL_RESOLVE_JS);
    script.push_str(action);
    script
}

/// Tap actions. Each resolves the real scroller, stashes it as
/// `window.__ironScrollTarget` for the hold ticks, and scrolls it.
/// A page-key tap moves a quarter of the target's visible height —
/// Gabriel found a near-full page too much.
const SCROLL_TOP_JS: &str = "(function () { var t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; t.scrollTo({ top: 0, behavior: 'smooth' }); })();";
const SCROLL_BOTTOM_JS: &str = "(function () { var t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; t.scrollTo({ top: t.scrollHeight, behavior: 'smooth' }); })();";
const SCROLL_PAGE_DOWN_JS: &str = "(function () { var t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; t.scrollBy({ top: t.clientHeight * 0.25, behavior: 'smooth' }); })();";
const SCROLL_PAGE_UP_JS: &str = "(function () { var t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; t.scrollBy({ top: -t.clientHeight * 0.25, behavior: 'smooth' }); })();";

/// Hold ticks: reuse the target stashed by the press, re-resolving
/// only if it has left the document. Small instant steps at tick
/// rate read as one continuous scroll; 'smooth' here would restart
/// an animation on every tick and stutter. The step is 0.03 of the
/// target's visible height per 16 ms tick, roughly two pages a
/// second — unchanged from the window-scrolling version.
const SCROLL_TICK_DOWN_JS: &str = "(function () { var t = window.__ironScrollTarget; if (!t || !document.contains(t)) { t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; } t.scrollBy({ top: t.clientHeight * 0.03, behavior: 'auto' }); })();";
const SCROLL_TICK_UP_JS: &str = "(function () { var t = window.__ironScrollTarget; if (!t || !document.contains(t)) { t = window.__ironResolveScrollTarget(); window.__ironScrollTarget = t; } t.scrollBy({ top: -t.clientHeight * 0.03, behavior: 'auto' }); })();";

/// Hold-to-scroll state for the scroll-page-up / scroll-page-down
/// actions (PageUp/PageDown by default).
///
/// A tap is a single quarter-page scroll, driven directly by the
/// key-press handler. While the key stays held, a glib timer armed
/// by that first press takes over: after PAGE_SCROLL_HOLD_DELAY_MS
/// it scrolls in small steps until the matching key release stops
/// it.
/// GTK key repeat delivers extra press events for a held key; the
/// press handler recognises them (same key already recorded here)
/// and swallows them, so the repeat stream can't double-drive the
/// scroll alongside the timer.
struct PageScrollHold {
    /// The keyval currently held, if any.
    key: Option<gdk::Key>,
    /// Ticks elapsed since the hold was armed; the continuous phase
    /// starts once the ticks cover the initial delay.
    ticks: u32,
    /// The repeating timer driving the continuous phase.
    timer: Option<glib::SourceId>,
}

impl PageScrollHold {
    fn stop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        self.key = None;
        self.ticks = 0;
    }
}

/// (Re)load Iron's own chrome CSS (loading bar, insert-mode
/// indicator) into `provider`, with the theme accent colours baked
/// in as hex from the ThemeManager palette. Baked hex instead of
/// CSS var(--accent-color): GTK's parser rejects var() in colour
/// position on older GTK builds (see the provider's call site in
/// build_window). Called at window creation and again on every
/// theme change, so the chrome tracks the theme live.
fn load_iron_chrome_css(provider: &CssProvider, tm: &Rc<RefCell<ThemeManager>>) {
    let palette = tm.borrow().palette();
    provider.load_from_data(&format!(
        ".iron-loading-bar {{ min-height: 3px; background-color: transparent; }}\n\
         .iron-loading-bar > trough {{ min-height: 3px; background-color: transparent; border: none; }}\n\
         .iron-loading-bar > trough > progress {{ background-color: {accent}; border-radius: 0; min-height: 3px; }}\n\
         .iron-mode-indicator {{ background-color: alpha({accent}, 0.85); color: {on_accent}; font-size: 11px; font-weight: 600; padding: 2px 8px; border-radius: 4px; opacity: 0.9; }}\n\
         .iron-status-toast {{ background-color: alpha({accent}, 0.85); color: {on_accent}; font-size: 12px; font-weight: 600; padding: 4px 12px; border-radius: 4px; opacity: 0.95; }}\n\
         .gamepad-nav-highlight {{ background-color: alpha({accent}, 0.30); box-shadow: inset 4px 0 0 0 {accent}; font-weight: 700; }}\n",
        accent = palette.accent,
        on_accent = palette.on_accent,
    ));
}

fn build_window(
    app: &adw::Application,
    cfg: Rc<RefCell<Config>>,
    session_mgr: Rc<RefCell<SessionManager>>,
    history_mgr: Rc<RefCell<HistoryManager>>,
    bookmark_mgr: Rc<RefCell<BookmarkManager>>,
    initial_url: Option<&str>,
) -> adw::ApplicationWindow {
    let tm = Rc::new(RefCell::new(ThemeManager::new()));
    tm.borrow_mut().load();

    let window = adw::ApplicationWindow::new(app);
    window.set_default_size(1024, 768);
    window.set_title(Some("Iron"));
    let _icon_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("res/org.blueak.iron.svg")))
        .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("res/org.blueak.iron.svg"));

    let overlay = Overlay::new();

    let url = initial_url.map(|s| s.to_string()).unwrap_or_else(|| cfg.borrow().home_page.clone());
    // Welcome page: a window opened with no URL to restore shows
    // it instead of the home page — but only while home_page is
    // still the built-in default. A user who set their own home
    // page gets exactly that page, as before; explicit URLs
    // (command line, duplicate, target=_blank) are untouched. The
    // browser is created on about:blank and the generated page is
    // loaded over it once the view exists (see below).
    let show_welcome = initial_url.is_none() && cfg.borrow().uses_default_home_page();
    let url = if show_welcome {
        "about:blank".to_string()
    } else {
        url
    };
    let network_session = session_mgr.borrow().network_session_clone();
    
    // Resolve the effective colour scheme string *before* creating the WebView
    // so it can be applied atomically on construction.
    let effective_scheme = match cfg.borrow().color_scheme_mode {
        crate::config::ColorSchemeMode::MatchSystem => {
            if crate::noctalia::is_dark_preferred() { "dark" } else { "light" }
        }
        crate::config::ColorSchemeMode::Dark => "dark",
        crate::config::ColorSchemeMode::Light => "light",
    };
    
    // Create download_mgr BEFORE browser so we can attach it to the session.
    let download_mgr: Rc<RefCell<DownloadManager>> = Rc::new(RefCell::new(DownloadManager::new()));

    let cef_domains_mgr: Rc<RefCell<crate::engine_domains::CefDomainList>> =
        Rc::new(RefCell::new(crate::engine_domains::CefDomainList::load()));

    // Chromium handoff at window creation: in a build without the
    // CEF engine (every CI/Homebrew release — the feature is opt-in
    // and CI builds without it), a listed URL used to fall through
    // to WebKit silently, which is why "chromium mode" appeared to
    // do nothing at all. Hand it to an external Chromium-family
    // browser instead and open this window on about:blank; in-page
    // navigations to listed domains are intercepted separately by
    // the navigation guard below.
    let url = if crate::chromium::needs_handoff(&url, &cef_domains_mgr.borrow()) {
        crate::chromium::open_external_chromium(&url);
        "about:blank".to_string()
    } else {
        url
    };

    // The borrow of cef_domains_mgr is scoped to this block:
    // cef_domains_mgr itself is cloned into the key/command closures
    // further below, which a longer-lived Ref would forbid.
    let browser = {
        let cef_domains = cef_domains_mgr.borrow();
        crate::engine::Browser::open(
            &url,
            Some(&network_session),
            Some(&effective_scheme),
            &cef_domains,
        ).unwrap_or_else(|e| {
            eprintln!("Failed to create browser (engine={}): {}", if cef_domains.matches(&url) { "cef" } else { "webkit" }, e);
            crate::engine::Browser::open(
                "about:blank",
                Some(&network_session),
                Some(&effective_scheme),
                &crate::engine_domains::CefDomainList::default_empty(),
            ).expect("Fallback browser creation failed")
        })
    };
    
    // Attach download handler to the WebView's actual NetworkSession so
    // it receives download-started signals from the same session the
    // WebView is using.
    let wv_network_session = browser.network_session().unwrap_or_else(|| {
        eprintln!("[Download] WebView has no network session, falling back to session_mgr");
        session_mgr.borrow().network_session_clone()
    });
    if let Some(webkit_ref) = browser.as_webkit() {
        DownloadManager::attach(&wv_network_session, download_mgr.clone(), webkit_ref, &window);
    } else {
        eprintln!("[Download] CEF-backed tab — download manager not yet wired for this engine");
    }

    // Whether this window is currently showing the welcome page.
    // Cleared by the first real navigation (see the history hookup
    // below); the theme-change callback consults it before
    // regenerating the page.
    let welcome_active = Rc::new(RefCell::new(show_welcome));

    if !show_welcome {
        history_mgr.borrow_mut().add(&url, Some("Loading..."));
    }

    overlay.set_child(Some(browser.widget()));

    // Thin bottom-of-window loading bar, in the theme's accent color.
    // Non-intrusive by design: 3px tall, only visible while a page is
    // actually loading, pinned to the very bottom edge. (The insert-mode
    // indicator is also bottom-anchored but sits 10px above the bottom
    // edge, so it clears this bar.)
    //
    // Two visibility guards, both learned from a "bar is never seen"
    // report (Dec 24, 2026; reproduced headless — the mechanism worked,
    // but a 2px sliver at WebKit's raw estimate is easy to miss on a
    // real load): while loading, the filled fraction never drops below
    // MIN_FRACTION (WebKit estimates sit near 0 until first data, then
    // jump), and when a load completes the full bar lingers briefly
    // before hiding, so a fast load still registers as a flash of
    // accent at the bottom edge instead of nothing at all.
    const LOADING_BAR_MIN_FRACTION: f64 = 0.08;
    const LOADING_BAR_LINGER: std::time::Duration = std::time::Duration::from_millis(500);
    let loading_bar = ProgressBar::new();
    loading_bar.add_css_class("iron-loading-bar");
    loading_bar.set_valign(Align::End);
    loading_bar.set_halign(Align::Fill);
    loading_bar.set_visible(false);
    overlay.add_overlay(&loading_bar);
    {
        let loading_bar = loading_bar.clone();
        let hide_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        browser.connect_progress(move |progress, is_loading| {
            if is_loading {
                if let Some(id) = hide_source.borrow_mut().take() {
                    id.remove();
                }
                loading_bar.set_visible(true);
                loading_bar.set_fraction(progress.max(LOADING_BAR_MIN_FRACTION));
            } else if loading_bar.is_visible() {
                loading_bar.set_fraction(1.0);
                if hide_source.borrow().is_none() {
                    let bar = loading_bar.clone();
                    let hide = hide_source.clone();
                    let id = glib::timeout_add_local_once(LOADING_BAR_LINGER, move || {
                        bar.set_visible(false);
                        *hide.borrow_mut() = None;
                    });
                    *hide_source.borrow_mut() = Some(id);
                }
            }
        });
    }

    // Insert-mode indicator widget itself — wired up to input_mode's
    // on_change callback further below, once input_mode exists.
    let mode_indicator = Label::new(None);
    mode_indicator.add_css_class("iron-mode-indicator");
    mode_indicator.set_halign(Align::End);
    mode_indicator.set_valign(Align::End);
    mode_indicator.set_margin_end(10);
    mode_indicator.set_margin_bottom(10);
    mode_indicator.set_visible(false);
    overlay.add_overlay(&mode_indicator);

    // Transient status toast: a bottom-centre line that
    // confirms an action the pad flow otherwise performs
    // silently (bookmark added/removed — the Dec 29 audit:
    // two confirms and zero visible feedback). Driven through
    // show_status_toast; the slot holds the pending hide timer
    // so a second message replaces the first cleanly.
    let status_toast = Label::new(None);
    status_toast.add_css_class("iron-status-toast");
    status_toast.set_halign(Align::Center);
    status_toast.set_valign(Align::End);
    status_toast.set_margin_bottom(10);
    status_toast.set_visible(false);
    overlay.add_overlay(&status_toast);
    let status_toast_slot: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    let compat_mgr: Rc<RefCell<compat::CompatList>> = Rc::new(RefCell::new(compat::CompatList::load()));
    window.set_content(Some(&overlay));

    let hints: Rc<RefCell<HintManager>> = Rc::new(RefCell::new(HintManager::new()));
    let cmd_overlay: Rc<RefCell<Option<GtkBox>>> = Rc::new(RefCell::new(None));
    let settings_overlay: Rc<RefCell<Option<settings::SettingsOverlay>>> = Rc::new(RefCell::new(None));
    let history_overlay: Rc<RefCell<Option<GtkBox>>> = Rc::new(RefCell::new(None));
    let find_overlay: Rc<RefCell<FindOverlay>> = Rc::new(RefCell::new(FindOverlay::new()));
    find_overlay.borrow_mut().bind(find_overlay.clone());
    let input_mode = crate::input_mode::InputMode::new();

    {
        let input_mode_bridge = input_mode.clone();
        browser.setup_input_mode_bridge(move |msg| {
            input_mode_bridge.handle_bridge_message(msg);
        });
    }

    // Chromium handoff for navigations that happen inside this
    // window (link clicks, form posts, JS navigations, redirects):
    // engine selection at window creation can't see those, so every
    // navigation policy decision is checked against the Chromium
    // domain list. In a build without the CEF engine, a match is
    // handed to an external Chromium-family browser and the WebKit
    // navigation is cancelled (Iron stays on the current page).
    {
        let cef_domains_guard = cef_domains_mgr.clone();
        browser.setup_navigation_guard(move |uri| {
            if crate::chromium::needs_handoff(uri, &cef_domains_guard.borrow()) {
                crate::chromium::open_external_chromium(uri);
                return true;
            }
            false
        });
    }

    // Hint mode: the page-side code reports when it finished on its
    // own (auto-click on the last matching hint, or a commit click)
    // so Rust-side state can be cleared. Without this sync the key
    // handler kept treating the mode as active after the hints were
    // gone and swallowed the user's typing.
    {
        let hints_bridge = hints.clone();
        browser.setup_hint_bridge(move || {
            hints_bridge.borrow_mut().note_js_finished();
        });
    }

    browser.setup_file_chooser(
        gtk4::prelude::Cast::upcast::<gtk4::Window>(window.clone()),
    );
    // target=_blank / window.open: Iron is one window per page, so
    // a page asking for a new view gets a real new Iron window —
    // the same window-creation path "duplicate" uses. (The wrapper
    // used to satisfy WebKit's create signal with an invisible
    // related view; see webkit_browser.rs for what that broke.)
    {
        let app_nw = app.clone();
        let cfg_nw = cfg.clone();
        let session_mgr_nw = session_mgr.clone();
        let history_mgr_nw = history_mgr.clone();
        let bookmark_mgr_nw = bookmark_mgr.clone();
        browser.setup_new_window_handler(move |url| {
            let _ = build_window(
                &app_nw,
                cfg_nw.clone(),
                session_mgr_nw.clone(),
                history_mgr_nw.clone(),
                bookmark_mgr_nw.clone(),
                Some(&url),
            );
        });
    }
    browser.setup_load_failure_recovery();
    // Favicon capture for the welcome page's real icons (see
    // favicon.rs).
    browser.setup_favicon_capture();
    // Welcome-page pin/unpin (see welcome.rs): the page posts
    // "pin\t<url>\t<title>" / "unpin\t<url>"; update the
    // config, save it, and re-render the page in this view.
    {
        let cfg_pin = cfg.clone();
        let tm_pin = tm.clone();
        let history_pin = history_mgr.clone();
        let bookmark_pin = bookmark_mgr.clone();
        let download_pin = download_mgr.clone();
        let browser_pin = browser.clone();
        browser.setup_welcome_bridge(move |msg| {
            let mut parts = msg.split('\t');
            match (parts.next(), parts.next()) {
                (Some("pin"), Some(url)) => {
                    let title = parts.next().unwrap_or("").to_string();
                    let mut c = cfg_pin.borrow_mut();
                    if !c.pinned_sites.iter().any(|p| p.url == url) {
                        c.pinned_sites.push(crate::config::PinnedSite {
                            url: url.to_string(),
                            title,
                        });
                        let _ = c.save();
                    }
                }
                (Some("unpin"), Some(url)) => {
                    let mut c = cfg_pin.borrow_mut();
                    let before = c.pinned_sites.len();
                    c.pinned_sites.retain(|p| p.url != url);
                    if c.pinned_sites.len() != before {
                        let _ = c.save();
                    }
                }
                _ => return,
            }
            browser_pin.load_html(&welcome_html(
                &tm_pin,
                &history_pin,
                &cfg_pin,
                &bookmark_pin,
                &download_pin,
            ));
        });
    }
    // Captive-portal TLS proceed prompt (hotel Wi-Fi): armed only
    // by :wifi-login / its keybinding, never for ordinary loads.
    browser.setup_portal_support(gtk4::prelude::Cast::upcast::<gtk4::Window>(window.clone()));

    if show_welcome {
        browser.load_html(&welcome_html(&tm, &history_mgr, &cfg, &bookmark_mgr, &download_mgr));
    }

    {
        let history_mgr_nav = history_mgr.clone();
        let welcome_active_nav = welcome_active.clone();
        browser.connect_navigation(move |url, title| {
            // Internal loads are not history: about:blank (blank
            // windows, the Chromium handoff, the welcome page's
            // substrate) would otherwise surface as junk entries
            // in the palette and the welcome page's own lists.
            if url.is_empty() || url == "about:blank" {
                return;
            }
            *welcome_active_nav.borrow_mut() = false;
            history_mgr_nav.borrow_mut().add(&url, title.as_deref());
        });
    }
    // Mode state is per-page. The hint module lives in the old
    // page's JS context (navigation wipes it), and insert mode's
    // meaning — "keys go to the field I'm typing in" — doesn't
    // carry across a navigation either. Reset both on every
    // committed navigation so the user never lands on a fresh page
    // with Iron's bindings silently dead (hint mode with no hints,
    // insert mode with no field): a recurring "the browser stopped
    // responding to keys" failure. No-ops when neither mode is
    // active, e.g. on the initial load.
    {
        let hints_nav = hints.clone();
        let input_mode_nav = input_mode.clone();
        let browser_nav = browser.clone();
        browser.connect_navigation(move |_url, _title| {
            if hints_nav.borrow().active {
                hints_nav.borrow_mut().deactivate(&browser_nav);
            }
            if input_mode_nav.is_active() {
                input_mode_nav.deactivate(&browser_nav);
            }
        });
    }
    {
        let history_mgr_title = history_mgr.clone();
        browser.connect_title_changed(move |url, title| {
            history_mgr_title.borrow_mut().update_title(&url, &title);
        });
    }

    // Insert-mode indicator: intentionally shows nothing at all in
    // normal mode (the common case) and only appears as a small
    // corner badge while insert mode is active, so it never competes
    // for attention with the page itself.
    {
        let mode_indicator = mode_indicator.clone();
        // The badge shows INSERT while typing (the state the user
        // must be able to see to escape it) and GAMEPAD whenever
        // gamepad mode is in effect for this installation — the
        // mode changes what keys mean, so its presence is shown
        // rather than left implicit. Gamepad state is read from
        // config at window build; the key handler re-reads config
        // live on every press, so a mid-session config change
        // takes effect in behaviour immediately and in the badge
        // from the next window.
        let gamepad_badge = cfg.borrow().gamepad_mode_enabled();
        if gamepad_badge {
            mode_indicator.set_text("-- GAMEPAD --");
            mode_indicator.set_visible(true);
        }
        input_mode.on_change(move |active| {
            if active {
                mode_indicator.set_text("-- INSERT --");
                mode_indicator.set_visible(true);
            } else if gamepad_badge {
                mode_indicator.set_text("-- GAMEPAD --");
                mode_indicator.set_visible(true);
            } else {
                mode_indicator.set_visible(false);
            }
        });
    }

    let noctalia_provider = CssProvider::new();
    tm.borrow().apply_gtk_css(&noctalia_provider);
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::RootExt::display(&window),
        &noctalia_provider,
        STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // Separate provider for Iron's own chrome (loading bar, mode
    // indicator) — kept apart from noctalia_provider above since that
    // one gets fully replaced wholesale on every theme reload, which
    // would otherwise wipe these classes out until the next reload.
    // The accent colours are baked in as hex from the ThemeManager
    // palette (see load_iron_chrome_css) rather than referenced via
    // CSS var(--accent-color): GTK's CSS parser rejects var() in a
    // colour position on older GTK (4.14 logs "Theme parser error:
    // Expected a valid color" and the fill silently falls back), so
    // the variable route made the loading bar's colour depend on the
    // GTK build's var() handling. The provider is reloaded with the
    // fresh palette on every theme change (the on_change callback
    // below and the ReloadTheme command), so it still tracks the
    // theme live.
    let iron_chrome_provider = CssProvider::new();
    load_iron_chrome_css(&iron_chrome_provider, &tm);
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::RootExt::display(&window),
        &iron_chrome_provider,
        STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    // All command overlay theming is now in Noctalia's ThemeManager CSS
    // to avoid provider-priority conflicts at STYLE_PROVIDER_PRIORITY_APPLICATION.

    let hints_clone = hints.clone();
    let cmd_overlay_clone = cmd_overlay.clone();
    let settings_overlay_clone = settings_overlay.clone();
    let history_overlay_clone = history_overlay.clone();
    let window_clone = window.clone();
    let browser_ref = browser.clone();
    let cfg_clone = cfg.clone();
    let app_clone = app.clone();
    let find_overlay_clone = find_overlay.clone();
    let input_mode_clone = input_mode.clone();
    let overlay_clone = overlay.clone();
    let download_mgr_clone = download_mgr.clone();
    let history_mgr_clone = history_mgr.clone();
    let bookmark_mgr_clone = bookmark_mgr.clone();
    let session_mgr_clone = session_mgr.clone();
    let compat_mgr_clone = compat_mgr.clone();
    let status_toast_clone = status_toast.clone();
    let status_toast_slot_clone = status_toast_slot.clone();

    let tm_watch = tm.clone();
    let noctalia_provider_watch = noctalia_provider.clone();
    let iron_chrome_provider_clone = iron_chrome_provider.clone();
    let cfg_watch = cfg.clone();

    let browser_watch = browser.clone();

    // Hold-to-scroll state for PageUp/PageDown (see PageScrollHold).
    // The press handler below owns one handle; the release handler
    // connected after it owns the other.
    let page_scroll_hold = Rc::new(RefCell::new(PageScrollHold {
        key: None,
        ticks: 0,
        timer: None,
    }));
    let page_scroll_hold_release = page_scroll_hold.clone();

    let key_ctl = EventControllerKey::new();
    // CAPTURE phase (not the default Bubble/Target) is what makes this
    // work at all: it means this controller sees every keypress
    // BEFORE it's dispatched down to the focused child widget — in
    // particular, before WebKit's own internal handling for a
    // focused DOM input element gets a chance to consume it. Without
    // this, a page that calls `.focus()` on an input (autofocus)
    // silently steals all subsequent keystrokes with no way back,
    // since WebKit would swallow them before they ever reached this
    // controller.
    key_ctl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    key_ctl.connect_key_pressed(move |_, keyval, _keycode, modifier| {
        // Settings overlay close: checked first, ahead of the focus
        // gate below, so it's guaranteed to fire regardless of
        // whatever GTK's focus-chain happens to be doing — mirrors
        // the same reliable pattern already used for hints/find
        // (tracked as shared state, checked at the window level)
        // rather than depending on a widget-local key controller and
        // grab_focus() interacting correctly with the capture-phase
        // change below.
        if keyval == gdk::Key::Escape {
            if settings_overlay_clone.borrow().is_some() {
                // Gamepad mode: Escape is a ladder here too, not
                // a slam. A dropdown popover owns the key (the
                // focused widget sits inside it; GTK closes the
                // popover itself), and the settings text
                // sub-state eats it to return to row navigation.
                // Both consultations run before the close; with
                // gamepad mode off, neither applies and Escape
                // closes exactly as before. The in-memory config
                // is current for this read — the Gamepad Mode
                // switch's own handler updates it in place.
                if cfg_clone.borrow().gamepad_mode_enabled() {
                    let focused = gtk4::prelude::RootExt::focus(&window_clone);
                    let focused_in_popover = focused
                        .as_ref()
                        .map(|w| widget_in_popover(w))
                        .unwrap_or(false);
                    if focused_in_popover {
                        return glib::Propagation::Proceed;
                    }
                    let nav_and_root = settings_overlay_clone
                        .borrow()
                        .as_ref()
                        .map(|ov| (ov.nav.clone(), ov.root.clone()));
                    if let Some((nav, root)) = nav_and_root {
                        // The text sub-state, or — the
                        // mixed-input case — an Entry inside the
                        // settings overlay focused directly (a
                        // touch tap into a field): Escape leaves
                        // the field for row navigation instead of
                        // closing the overlay.
                        let root_widget: gtk4::Widget = root.upcast();
                        let entry_focused = focused
                            .as_ref()
                            .map(|w| {
                                let mut cur = Some(w.clone());
                                let mut saw_entry = false;
                                while let Some(x) = cur {
                                    if x.downcast_ref::<gtk4::Entry>().is_some() {
                                        saw_entry = true;
                                    }
                                    if x == root_widget {
                                        return saw_entry;
                                    }
                                    cur = x.parent();
                                }
                                false
                            })
                            .unwrap_or(false);
                        if nav.borrow().in_text() || entry_focused {
                            nav.borrow_mut().exit_text();
                            return glib::Propagation::Stop;
                        }
                    }
                }
                if let Some(ov) = settings_overlay_clone.borrow_mut().take() {
                    ov.root.unparent();
                    crate::overlay_marker::release("settings");
                    // Matches the command palette's own Escape handler
                    // below — without this, focus is left dangling after
                    // close, and every subsequent keybinding (Ctrl+i,
                    // hint, find, etc) silently does nothing until the
                    // user manually clicks back into the page, since they
                    // all require the webview to hold focus.
                    browser_ref.widget().grab_focus();
                    return glib::Propagation::Stop;
                }
            }
            if let Some(box_widget) = history_overlay_clone.borrow_mut().take() {
                box_widget.unparent();
                browser_ref.widget().grab_focus();
                return glib::Propagation::Stop;
            }
        }

        // Capture phase means this runs before ANY focused widget in
        // the window sees the key — not just the webview, but also
        // Iron's own GTK widgets (the `:command` palette entry,
        // settings fields, history search box, etc). The interception
        // above is only meant for the webview's focused DOM content;
        // Iron's own text entries need completely normal key handling
        // (typing, Tab-completion, their own Enter/activate signal).
        // Gate on focus: if the webview itself doesn't currently hold
        // focus, step out of the way immediately.
        let focused_is_webview = gtk4::prelude::RootExt::focus(&window_clone)
            .map(|w| w == *browser_ref.widget())
            .unwrap_or(false);
        if !focused_is_webview {
            return glib::Propagation::Proceed;
        }

        let hints_active = hints_clone.borrow().active;
        cfg_clone.borrow_mut().reload();

        if hints_active {
            // Gamepad mode (docs/gamepad-mode.md): hint input is
            // button tokens, translated from the key events the
            // pad's Iron layer sends (gamepad::token_for_key) and
            // prefix-matched exactly like keyboard mode's letters.
            // Escape cancels and Backspace unwinds one token, as
            // in keyboard mode; Enter commits an exact match, and
            // so does Ctrl+Comma — the R3 button's key in the Iron
            // layer, the in-layer commit for a short label that
            // prefixes longer ones. Everything else is swallowed:
            // a key that is not a token button must not disturb
            // the sequence. Checked per-press against live config
            // (reloaded just above), so the settings toggle takes
            // effect without a restart.
            if cfg_clone.borrow().gamepad_mode_enabled() {
                match keyval {
                    gdk::Key::Escape => {
                        hints_clone.borrow_mut().deactivate(&browser);
                    }
                    gdk::Key::BackSpace => {
                        hints_clone.borrow_mut().handle_token_backspace(&browser);
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                        hints_clone.borrow_mut().commit(&browser);
                    }
                    _ => {
                        let ctrl = modifier.contains(gdk::ModifierType::CONTROL_MASK);
                        let alt = modifier.contains(gdk::ModifierType::ALT_MASK);
                        let shift = modifier.contains(gdk::ModifierType::SHIFT_MASK);
                        let name = Config::keyval_to_string(keyval);
                        if name == "comma" && ctrl && !alt && !shift {
                            hints_clone.borrow_mut().commit(&browser);
                        } else if let Some(token) =
                            crate::gamepad::token_for_key(&name, ctrl, alt, shift)
                        {
                            hints_clone.borrow_mut().handle_token(token, &browser);
                        }
                    }
                }
                return glib::Propagation::Stop;
            }
            match keyval {
                gdk::Key::Escape => {
                    hints_clone.borrow_mut().deactivate(&browser);
                    return glib::Propagation::Stop;
                }
                gdk::Key::BackSpace => {
                    hints_clone.borrow_mut().handle_backspace(&browser);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                    hints_clone.borrow_mut().commit(&browser);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Down => {
                    hints_clone.borrow_mut().select_next(&browser);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Up => {
                    hints_clone.borrow_mut().select_prev(&browser);
                    return glib::Propagation::Stop;
                }
                // Pure modifier presses are not input to the hint
                // filter and must not change mode state. The old
                // catch-all deactivated hint mode on ANY
                // non-graphic key, so brushing Shift or Ctrl
                // cancelled the mode mid-use.
                gdk::Key::Shift_L | gdk::Key::Shift_R
                | gdk::Key::Control_L | gdk::Key::Control_R
                | gdk::Key::Alt_L | gdk::Key::Alt_R
                | gdk::Key::Meta_L | gdk::Key::Meta_R
                | gdk::Key::Super_L | gdk::Key::Super_R
                | gdk::Key::Caps_Lock | gdk::Key::ISO_Level3_Shift => {
                    return glib::Propagation::Stop;
                }
                _ if keyval.to_unicode().is_some_and(|c| c.is_ascii_graphic()) => {
                    // handle_key itself ignores characters that
                    // can't appear in a hint label, so they no
                    // longer poison the typed prefix.
                    if let Some(c) = keyval.to_unicode() {
                        hints_clone.borrow_mut().handle_key(c, &browser);
                    }
                    return glib::Propagation::Stop;
                }
                _ => {
                    // Any other key (Tab, F-keys, …) is swallowed
                    // without changing state. Hint mode exits only
                    // via Escape, Enter-commit, or a click the JS
                    // side reports through the hint bridge —
                    // deterministic exits are what make the mode
                    // feel reliable instead of capricious.
                    return glib::Propagation::Stop;
                }
            }
        }

        let find_active = find_overlay_clone.borrow().active;
        if find_active {
            match keyval {
                gdk::Key::Escape => {
                    find_overlay_clone.borrow_mut().deactivate(&overlay_clone);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                    find_overlay_clone.borrow().search_next();
                    return glib::Propagation::Stop;
                }
                gdk::Key::n => {
                    find_overlay_clone.borrow().search_next();
                    return glib::Propagation::Stop;
                }
                gdk::Key::p => {
                    find_overlay_clone.borrow().search_previous();
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }

        // Insert mode: while active, let keys fall through to the
        // page (so typing into a field works normally) except
        // Escape, which exits back to normal mode and blurs whatever
        // the page has focused. This check runs before the general
        // keybinding dispatch below, so insert mode takes priority
        // over Iron's own shortcuts while it's active — matching the
        // vim convention that insert mode "owns" the keyboard until
        // you explicitly leave it.
        if input_mode_clone.is_active() {
            match keyval {
                gdk::Key::Escape => {
                    input_mode_clone.deactivate(&browser_ref);
                    return glib::Propagation::Stop;
                }
                _ => {
                    // Repeated presses of whichever key is bound to
                    // "insert" (Ctrl+i by default) cycle focus to the
                    // next writable field instead of falling through
                    // to the page — checked here, ahead of the
                    // catch-all Proceed below, so it takes priority
                    // over whatever the page would otherwise do with
                    // that keystroke.
                    if let Some(binding) = cfg_clone.borrow().get_binding_by_keyval(keyval, &modifier) {
                        if binding.action == "insert" {
                            input_mode_clone.focus_next(&browser_ref);
                            return glib::Propagation::Stop;
                        }
                    }
                    return glib::Propagation::Proceed;
                }
            }
        }

        if let Some(binding) = cfg_clone.borrow().get_binding_by_keyval(keyval, &modifier) {
            match binding.action.as_str() {
                "hint" => {
                    let gamepad = cfg_clone.borrow().gamepad_mode_enabled();
                    hints_clone.borrow_mut().activate(&browser, gamepad);
                    return glib::Propagation::Stop;
                }
                "insert" => {
                    input_mode_clone.activate_and_focus_first(&browser_ref);
                    // Consume the Ctrl+i keypress itself — the page
                    // shouldn't see it once we're about to hand it
                    // keyboard control.
                    return glib::Propagation::Stop;
                }
                "scroll-top" => {
                    browser_ref.execute_js(&scroll_script(SCROLL_TOP_JS));
                    return glib::Propagation::Stop;
                }
                "scroll-bottom" => {
                    browser_ref.execute_js(&scroll_script(SCROLL_BOTTOM_JS));
                    return glib::Propagation::Stop;
                }
                "scroll-page-up" | "scroll-page-down" => {
                    let down = binding.action == "scroll-page-down";
                    // GTK key repeat: holding the key delivers a
                    // stream of extra press events. If this press is
                    // a repeat of the key already being held, the
                    // hold timer armed by the first press owns the
                    // scrolling — swallow the repeat so the two can't
                    // double-drive it.
                    if page_scroll_hold.borrow().key == Some(keyval) {
                        return glib::Propagation::Stop;
                    }
                    // Fresh press (or the other scroll key taking
                    // over mid-hold): reset any prior hold, do the
                    // quarter-page scroll a tap means, then arm the
                    // hold timer in case the key stays down.
                    page_scroll_hold.borrow_mut().stop();
                    browser_ref.execute_js(&scroll_script(if down {
                        SCROLL_PAGE_DOWN_JS
                    } else {
                        SCROLL_PAGE_UP_JS
                    }));
                    let hold = page_scroll_hold.clone();
                    let tick_browser = browser.clone();
                    let tick_window = window_clone.clone();
                    let tick_js = scroll_script(if down {
                        SCROLL_TICK_DOWN_JS
                    } else {
                        SCROLL_TICK_UP_JS
                    });
                    let timer = glib::timeout_add_local(
                        std::time::Duration::from_millis(u64::from(PAGE_SCROLL_TICK_MS)),
                        move || {
                            // Scroll only while the webview still
                            // holds focus — the same gate the press
                            // handler applies. If focus moved on,
                            // idle until the key release stops the
                            // timer.
                            let focused_is_webview =
                                gtk4::prelude::RootExt::focus(&tick_window)
                                    .map(|w| w == *tick_browser.widget())
                                    .unwrap_or(false);
                            if focused_is_webview {
                                let ticks = {
                                    let mut hold = hold.borrow_mut();
                                    hold.ticks += 1;
                                    hold.ticks
                                };
                                // Small instant steps at tick rate
                                // read as one continuous scroll;
                                // 'smooth' here would restart an
                                // animation on every tick and stutter.
                                if ticks * PAGE_SCROLL_TICK_MS >= PAGE_SCROLL_HOLD_DELAY_MS {
                                    tick_browser.execute_js(&tick_js);
                                }
                            }
                            glib::ControlFlow::Continue
                        },
                    );
                    let mut hold = page_scroll_hold.borrow_mut();
                    hold.key = Some(keyval);
                    hold.ticks = 0;
                    hold.timer = Some(timer);
                    return glib::Propagation::Stop;
                }
                "command" => {
                    if cmd_overlay_clone.borrow().is_some() {
                        return glib::Propagation::Proceed;
                    }

                    let full_overlay = GtkBox::new(Orientation::Vertical, 0);
                    full_overlay.add_css_class("command-overlay");
                    full_overlay.add_css_class("background");
                    full_overlay.set_halign(Align::Fill);
                    full_overlay.set_valign(Align::Fill);

                    let entry = Entry::new();
                    entry.set_placeholder_text(Some("Type a command..."));
                    entry.set_margin_top(16);
                    entry.set_margin_start(80);
                    entry.set_margin_end(80);
                    entry.add_css_class("command-entry");
                    full_overlay.append(&entry);

                    let columns = GtkBox::new(Orientation::Horizontal, 12);
                    columns.set_homogeneous(true);
                    columns.set_margin_start(80);
                    columns.set_margin_end(80);
                    columns.set_margin_top(8);
                    columns.set_vexpand(true);

                    let left_col = GtkBox::new(Orientation::Vertical, 4);
                    left_col.add_css_class("command-col");
                    left_col.set_size_request(280, -1);
                    left_col.set_vexpand(true);
                    left_col.set_valign(Align::Fill);
                    let cmd_title_lbl = Label::new(Some("Commands"));
                    cmd_title_lbl.add_css_class("command-col-title");
                    cmd_title_lbl.set_halign(Align::Start);
                    left_col.append(&cmd_title_lbl);
                    let cmd_list_widget = ListBox::new();
                    cmd_list_widget.set_selection_mode(SelectionMode::None);
                    // The bordered column box must NOT be the
                    // scrolled window's child. As the viewport's
                    // child, the box's frame was clipped/overpainted
                    // by the scrolled window's own rendering (the
                    // top edge and upper corners of every column
                    // rendered incomplete — the frame never closed).
                    // The frame now wraps the scrolled window: the
                    // box owns the border, the list scrolls inside
                    // it, and the title stays put while scrolling.
                    let left_scroll = ScrolledWindow::builder().vexpand(true).child(&cmd_list_widget).build();
                    left_col.append(&left_scroll);
                    columns.append(&left_col);

                    let center_col = GtkBox::new(Orientation::Vertical, 4);
                    center_col.add_css_class("command-col");
                    center_col.set_size_request(280, -1);
                    center_col.set_vexpand(true);
                    center_col.set_valign(Align::Fill);
                    let hist_title_lbl = Label::new(Some("History"));
                    hist_title_lbl.add_css_class("command-col-title");
                    hist_title_lbl.set_halign(Align::Start);
                    center_col.append(&hist_title_lbl);
                    let hist_list_widget = ListBox::new();
                    hist_list_widget.set_selection_mode(SelectionMode::None);
                    // Frame outside the scrolled window — see the
                    // Commands column for why.
                    let center_scroll = ScrolledWindow::builder().vexpand(true).child(&hist_list_widget).build();
                    center_col.append(&center_scroll);
                    columns.append(&center_col);

                    let right_col = GtkBox::new(Orientation::Vertical, 4);
                    right_col.add_css_class("command-col");
                    right_col.set_size_request(280, -1);
                    right_col.set_vexpand(true);
                    right_col.set_valign(Align::Fill);
                    let kb_title_lbl = Label::new(Some("Keybindings"));
                    kb_title_lbl.add_css_class("command-col-title");
                    kb_title_lbl.set_halign(Align::Start);
                    right_col.append(&kb_title_lbl);
                    let kb_list_widget = ListBox::new();
                    kb_list_widget.set_selection_mode(SelectionMode::None);
                    for b in &cfg_clone.borrow().normal.bindings {
                        let row = ListBoxRow::new();
                        let h = GtkBox::new(Orientation::Horizontal, 8);
                        h.set_margin_top(3);
                        h.set_margin_bottom(3);
                        h.set_margin_start(8);
                        h.set_margin_end(8);
                        let mod_str = if b.modifier.is_empty() {
                            "—".to_string()
                        } else {
                            b.modifier.join(" ").to_uppercase()
                        };
                        let mod_lbl = Label::new(Some(&mod_str));
                        mod_lbl.add_css_class("monospace");
                        mod_lbl.add_css_class("command-row-small");
                        mod_lbl.set_width_chars(10);
                        let key_lbl = Label::new(Some(&b.key));
                        key_lbl.add_css_class("monospace");
                        key_lbl.add_css_class("command-row-small");
                        key_lbl.set_width_chars(8);
                        let act_lbl = Label::new(Some(&b.action));
                        act_lbl.add_css_class("command-help");
                        act_lbl.set_hexpand(true);
                        act_lbl.set_halign(Align::Start);
                        h.append(&mod_lbl);
                        h.append(&key_lbl);
                        h.append(&act_lbl);
                        row.set_child(Some(&h));
                        kb_list_widget.append(&row);
                    }
                    // Escape's insert-mode-exit behavior isn't a
                    // configurable KeyBinding (same as its hint/find
                    // dismiss behavior above) — add it manually so
                    // this list is a complete picture, not just what
                    // happens to be data-driven.
                    {
                        let row = ListBoxRow::new();
                        let h = GtkBox::new(Orientation::Horizontal, 8);
                        h.set_margin_top(3);
                        h.set_margin_bottom(3);
                        h.set_margin_start(8);
                        h.set_margin_end(8);
                        let mod_lbl = Label::new(Some("—"));
                        mod_lbl.add_css_class("monospace");
                        mod_lbl.add_css_class("command-row-small");
                        mod_lbl.set_width_chars(10);
                        let key_lbl = Label::new(Some("escape"));
                        key_lbl.add_css_class("monospace");
                        key_lbl.add_css_class("command-row-small");
                        key_lbl.set_width_chars(8);
                        let act_lbl = Label::new(Some("exit insert mode"));
                        act_lbl.add_css_class("command-help");
                        act_lbl.set_hexpand(true);
                        act_lbl.set_halign(Align::Start);
                        h.append(&mod_lbl);
                        h.append(&key_lbl);
                        h.append(&act_lbl);
                        row.set_child(Some(&h));
                        kb_list_widget.append(&row);
                    }
                    // Frame outside the scrolled window — see the
                    // Commands column for why.
                    let right_scroll = ScrolledWindow::builder().vexpand(true).child(&kb_list_widget).build();
                    right_col.append(&right_scroll);
                    columns.append(&right_col);

                    full_overlay.append(&columns);

                    let esc_hint = Label::new(Some(if cfg_clone.borrow().gamepad_mode_enabled() {
                        "↑/↓ navigate · ←/→ column · RT confirm · B back · Enter populate/execute · Esc back/close · View dismisses the keyboard"
                    } else {
                        "↑/↓ navigate · Enter/Tab populate · Enter on populated command execute · Esc close"
                    }));
                    esc_hint.add_css_class("caption");
                    esc_hint.add_css_class("command-help");
                    esc_hint.set_margin_bottom(12);
                    full_overlay.append(&esc_hint);

                    let state = Rc::new(RefCell::new(OverlayState {
                        // The first command starts highlighted:
                        // a cold palette with no highlight made
                        // the first keypress blind (Dec 29
                        // audit). Row 0 is `duplicate` — visible,
                        // harmless, and Confirm on it does
                        // exactly what the highlight promises.
                        selected_cmd: 0,
                        selected_hist: -1,
                        active: OverlaySection::Command,
                        cmd_navigated: true,
                        hist_navigated: false,
                        bookmarks_only: false,
                    }));

                    let all_cmd_names: Vec<&str> = ALL_COMMANDS.iter().map(|(n, _)| *n).collect();

                    rebuild_cmd_list(&cmd_list_widget, &all_cmd_names, 0);
                    let initial = open_candidates(&history_mgr_clone, &bookmark_mgr_clone, "", 20);
                    rebuild_hist_list(&hist_list_widget, &initial, -1);
                    update_highlight(&state, &cmd_list_widget, &hist_list_widget, cfg_clone.borrow().gamepad_mode_enabled());

                    let wv_for_cmd = browser_ref.clone();
                    let browser_cmd = browser_ref.clone();
                    let cmd_overlay_c = cmd_overlay_clone.clone();
                    let cfg_cmd = cfg_clone.clone();
                    let app_for_cmd = app_clone.clone();
                    let find_overlay_cmd = find_overlay_clone.clone();
                    let overlay_cmd = overlay_clone.clone();
                    let settings_overlay_cmd = settings_overlay_clone.clone();
                    let history_overlay_cmd = history_overlay_clone.clone();
                    let download_mgr_cmd = download_mgr_clone.clone();
                    let session_mgr_cmd = session_mgr_clone.clone();
                    let history_mgr_cmd = history_mgr_clone.clone();
                    let bookmark_mgr_cmd = bookmark_mgr_clone.clone();
                    let tm_cmd = tm.clone();
                    let compat_mgr_cmd = compat_mgr_clone.clone();
                    let cef_domains_cmd = cef_domains_mgr.clone();
                    let noctalia_provider_cmd = noctalia_provider.clone();
                    let iron_chrome_provider_cmd = iron_chrome_provider_clone.clone();
                    let history_mgr_changed = history_mgr_clone.clone();
                    let bookmark_mgr_changed = bookmark_mgr_clone.clone();
                    let status_label_cmd = status_toast_clone.clone();
                    let status_slot_cmd = status_toast_slot_clone.clone();
                    let entry_state = state.clone();
                    let entry_cmd_list = cmd_list_widget.clone();
                    let entry_hist_list = hist_list_widget.clone();

                    entry.connect_changed(move |e| {
                        let text = e.text().to_string();
                        let cursor = e.position();
                        let space_pos = text.find(' ');
                        let (cmd_part, arg_part) = match space_pos {
                            Some(pos) => (&text[..pos], &text[pos + 1..]),
                            None => (&text[..], ""),
                        };

                        let in_command = space_pos.map_or(true, |pos| cursor as usize <= pos);
                        let mut st = entry_state.borrow_mut();
                        st.selected_cmd = -1;
                        st.selected_hist = -1;
                        st.cmd_navigated = false;
                        st.hist_navigated = false;

                        if in_command {
                            // Typing/filtering a command name: any
                            // bookmarks surface mode ends here —
                            // the user is back to picking a command.
                            st.bookmarks_only = false;
                            st.active = OverlaySection::Command;
                            let filtered = fuzzy::filter(&all_cmd_names.iter().copied().collect::<Vec<_>>(), cmd_part, 50);
                            let filtered_refs: Vec<&str> = filtered.into_iter().collect();
                            rebuild_cmd_list(&entry_cmd_list, &filtered_refs, -1);
                            let recent = open_candidates(&history_mgr_changed, &bookmark_mgr_changed, "", 20);
                            rebuild_hist_list(&entry_hist_list, &recent, -1);
                        } else if command::is_url_command(cmd_part) {
                            st.active = OverlaySection::History;
                            rebuild_cmd_list(&entry_cmd_list, &[cmd_part], -1);
                            // The `open` family fuzzy-matches history ∪
                            // bookmarks, bookmarks boosted — see
                            // bookmarks::merge_open_candidates. In
                            // bookmarks surface mode the column is
                            // bookmarks alone (fuzzy-matched against
                            // the argument when one is typed).
                            let filtered = if st.bookmarks_only {
                                if arg_part.is_empty() {
                                    bookmarks::bookmark_candidates(&bookmark_mgr_changed.borrow().all())
                                } else {
                                    bookmarks::merge_open_candidates(arg_part, Vec::new(), bookmark_mgr_changed.borrow().all(), 50)
                                }
                            } else {
                                open_candidates(&history_mgr_changed, &bookmark_mgr_changed, arg_part, 50)
                            };
                            rebuild_hist_list(&entry_hist_list, &filtered, -1);
                        } else {
                            st.bookmarks_only = false;
                            st.active = OverlaySection::Command;
                            let filtered = fuzzy::filter(
                                &all_cmd_names.iter().copied().collect::<Vec<_>>(),
                                &text,
                                50,
                            );
                            let filtered_refs: Vec<&str> = filtered.into_iter().collect();
                            rebuild_cmd_list(&entry_cmd_list, &filtered_refs, -1);
                            let recent = open_candidates(&history_mgr_changed, &bookmark_mgr_changed, "", 20);
                            rebuild_hist_list(&entry_hist_list, &recent, -1);
                        }
                    });

                    let cmd_overlay_inner = cmd_overlay_clone.clone();
                    let activate_cmd_list = cmd_list_widget.clone();
                    let activate_hist_list = hist_list_widget.clone();
                    let activate_state = state.clone();
                    entry.connect_activate(move |e| {
                        // Guard against a possible race between this
                        // native Entry "activate" signal and the
                        // custom EventControllerKey's own Return
                        // handler below (entry_key_ctl) — if there's
                        // a keyboard-navigated selection pending, do
                        // the same "populate, don't execute" fill
                        // here too, rather than trusting that the
                        // other handler's Propagation::Stop reliably
                        // wins the race and suppresses this signal
                        // from firing on the same keypress.
                        {
                            let st = activate_state.borrow();
                            let navigated = match st.active {
                                OverlaySection::Command => st.cmd_navigated && st.selected_cmd >= 0,
                                OverlaySection::History => st.hist_navigated && st.selected_hist >= 0,
                            };
                            if navigated {
                                let action = match st.active {
                                    OverlaySection::Command => {
                                        cmd_name_at_index(&activate_cmd_list, st.selected_cmd).map(|name| {
                                            if command::is_url_command(&name) {
                                                format!("{} ", name)
                                            } else {
                                                name
                                            }
                                        })
                                    }
                                    OverlaySection::History => {
                                        hist_url_at_index(&activate_hist_list, st.selected_hist).map(|url| {
                                            let text = e.text().to_string();
                                            if let Some(pos) = text.find(' ') {
                                                format!("{} {}", &text[..pos], url)
                                            } else {
                                                url
                                            }
                                        })
                                    }
                                };
                                drop(st);
                                if let Some(new_text) = action {
                                    e.set_text(&new_text);
                                    e.set_position(-1);
                                    activate_state.borrow_mut().cmd_navigated = false;
                                    activate_state.borrow_mut().hist_navigated = false;
                                }
                                return;
                            }
                        }

                        let text = e.text().to_string();
                        let compat = compat_mgr_cmd.clone();
                        let input = CommandInput::new(&text);
                        // Set when the command opens its own overlay
                        // (the 1Password picker) so the focus reclaim
                        // below does not steal the keyboard from it.
                        let mut overlay_owns_focus = false;
                        // Set when the command transforms the
                        // palette instead of finishing with it
                        // (the bookmarks surface): the palette
                        // stays open and keeps focus.
                        let mut keep_palette_open = false;
                        if let Some(cmd) = input.parse() {
                            match cmd {
                                command::Command::Open(raw) => {
                                    // Smart resolution (open_resolve.rs):
                                    // explicit URL/host first, then a
                                    // fuzzy history match, then
                                    // <word>.com, then search.
                                    let snapshot: Vec<crate::open_resolve::HistoryEntry> =
                                        history_mgr_cmd.borrow().all().iter().map(|h| {
                                            crate::open_resolve::HistoryEntry {
                                                url: h.url.clone(),
                                                title: h.title.clone(),
                                                visit_count: h.visit_count,
                                                last_visit: h.last_visit,
                                            }
                                        }).collect();
                                    let template = cfg_cmd.borrow().search.default_engine().map(|e| e.template.clone());
                                    let (url, kind) = crate::open_resolve::resolve_open_classified(&raw, &snapshot, template.as_deref());
                                    if !url.is_empty() {
                                        if crate::chromium::needs_handoff(&url, &cef_domains_cmd.borrow()) {
                                            crate::chromium::open_external_chromium(&url);
                                        } else if compat.borrow().matches(&url) {
                                            crate::compat::CompatList::open_external(&url);
                                        } else {
                                            // Omnibox search fallback:
                                            // a URL synthesized from
                                            // host-like typed text
                                            // (never a URL typed in
                                            // full) that turns out not
                                            // to resolve becomes a
                                            // search for the typed
                                            // text, not an error page.
                                            if matches!(kind, crate::open_resolve::OpenKind::HostLike | crate::open_resolve::OpenKind::BareWord) {
                                                let search_url = crate::open_resolve::search_url_for(&raw, template.as_deref());
                                                wv_for_cmd.arm_search_fallback(&url, &search_url);
                                            }
                                            wv_for_cmd.load_uri(&url);
                                        }
                                    }
                                }
                                command::Command::Back => { if wv_for_cmd.can_go_back() { wv_for_cmd.go_back(); } }
                                command::Command::Forward => { if wv_for_cmd.can_go_forward() { wv_for_cmd.go_forward(); } }
                                command::Command::Reload => wv_for_cmd.reload(),
                                command::Command::Duplicate => {
                                    let url = wv_for_cmd.get_url();
                                    let _ = build_window(&app_for_cmd, cfg_cmd.clone(), session_mgr_cmd.clone(), history_mgr_cmd.clone(), bookmark_mgr_cmd.clone(), Some(&url));
                                }
                                command::Command::CopyAddress => {
                                    let url = wv_for_cmd.get_url();
                                    if !url.is_empty() {
                                        if let Some(d) = gdk::Display::default() {
                                            d.clipboard().set_text(&url);
                                        }
                                    }
                                }
                                command::Command::Settings => {
                                    // Close the command overlay so the settings overlay owns focus.
                                    if let Some(bar) = cmd_overlay_inner.borrow_mut().take() {
                                        bar.unparent();
                                        crate::overlay_marker::release("palette");
                                    }
                                    open_settings(&overlay_cmd, cfg_cmd.clone(), &browser_cmd, &settings_overlay_cmd);
                                }
                                command::Command::NewWindowOpen(url) => {
                                    let _ = build_window(&app_for_cmd, cfg_cmd.clone(), session_mgr_cmd.clone(), history_mgr_cmd.clone(), bookmark_mgr_cmd.clone(), Some(&url));
                                }
                                command::Command::SetDefaultBrowser => {
                                    match ensure_local_desktop_file() {
                                        Ok(_path) => {
                                            let status = std::process::Command::new("xdg-settings")
                                                .args(["set", "default-url-scheme-handler", "https", "org.blueak.iron.desktop"])
                                                .status();
                                            match status {
                                                Ok(s) if s.success() => eprintln!("Iron is now the default browser"),
                                                Ok(s) => eprintln!("Failed to set default browser: {:?}", s.code()),
                                                Err(_) => eprintln!("Could not run xdg-settings"),
                                            }
                                            let _ = std::process::Command::new("xdg-settings")
                                                .args(["set", "default-url-scheme-handler", "http", "org.blueak.iron.desktop"])
                                                .status();
                                        }
                                        Err(e) => eprintln!("Could not install .desktop file: {}", e),
                                    }
                                }
                                command::Command::CacStatus => eprintln!("{}", cac::status_text()),
                                command::Command::SearchAdd(name, template) => {
                                    let mut cfg_mut = cfg_cmd.borrow_mut();
                                    cfg_mut.search.insert(search::SearchEngine { name, template });
                                    let _ = cfg_mut.save();
                                }
                                command::Command::SearchDel(name) => {
                                    let mut cfg_mut = cfg_cmd.borrow_mut();
                                    cfg_mut.search.remove(&name);
                                    let _ = cfg_mut.save();
                                }
                                command::Command::Search(query) => {
                                    if let Some(e) = cfg_cmd.borrow().search.default_engine().cloned() {
                                        let url = e.build_url(&query);
                                        if crate::chromium::needs_handoff(&url, &cef_domains_cmd.borrow()) {
                                            crate::chromium::open_external_chromium(&url);
                                        } else if compat_mgr_cmd.borrow().matches(&url) {
                                            crate::compat::CompatList::open_external(&url);
                                        } else {
                                            wv_for_cmd.load_uri(&url);
                                        }
                                    }
                                }
                                command::Command::Find(query) => {
                                    find_overlay_cmd.borrow_mut().activate(&overlay_cmd, &wv_for_cmd, cfg_cmd.clone());
                                    if let Some(ent) = &find_overlay_cmd.borrow().entry {
                                        ent.set_text(&query);
                                        ent.set_position(-1);
                                        ent.grab_focus();
                                    }
                                }
                                command::Command::Downloads => {
                                    let mgr = download_mgr_cmd.borrow();
                                    let recent = mgr.recent(10);
                                    if recent.is_empty() {
                                        eprintln!("No downloads yet");
                                    } else {
                                        for item in recent {
                                            let status = if item.done { "done" } else if item.failed { "failed" } else { "in progress" };
                                            eprintln!("{} [{}] - {}", item.filename, status, item.path);
                                        }
                                    }
                                }
                                command::Command::ClearSiteData => {
                                    if let Some(wv_wk) = wv_for_cmd.as_webkit() {
                                        session_mgr_cmd.borrow().clear_all_site_data(wv_wk);
                                    }
                                }
                                command::Command::ClearCookies => {
                                    if let Some(wv_wk) = wv_for_cmd.as_webkit() {
                                        session_mgr_cmd.borrow().clear_cookies(wv_wk);
                                    }
                                }
                                command::Command::History => {
                                    let hist_box = show_history_overlay(&overlay_cmd, history_mgr_cmd.clone(), wv_for_cmd.clone(), cfg_cmd.clone(), history_overlay_cmd.clone());
                                    // Escape-to-close handled centrally at the
                                    // window level now (same pattern as
                                    // Settings above), not via a widget-local
                                    // controller — see the Escape check near
                                    // the top of this key handler.
                                    *history_overlay_cmd.borrow_mut() = Some(hist_box.clone());
                                    hist_box.grab_focus();
                                }
                                command::Command::ClearHistory => {
                                    history_mgr_cmd.borrow_mut().clear();
                                    eprintln!("History cleared");
                                }
                                command::Command::DeleteHistory(url) => {
                                    history_mgr_cmd.borrow_mut().delete(&url);
                                    eprintln!("Deleted {} from history", url);
                                }
                                command::Command::BookmarkAdd(url) => {
                                    let current_url = wv_for_cmd.get_url();
                                    let target = url.unwrap_or_else(|| current_url.clone());
                                    if target.is_empty() {
                                        eprintln!("[bookmark] No page to bookmark");
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, "No page to bookmark");
                                    } else {
                                        // Bookmarking the page we're on
                                        // captures its real title; an
                                        // explicit URL is stored bare
                                        // (the title fills in from
                                        // history/Linkding later).
                                        let title = if target == current_url {
                                            wv_for_cmd.get_title()
                                        } else {
                                            String::new()
                                        };
                                        bookmark_mgr_cmd.borrow_mut().add(&target, &title, &[]);
                                        eprintln!("[bookmark] Added: {}", target);
                                        // The pad flow performs this
                                        // silently otherwise (Dec 29
                                        // audit): say it on screen.
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, &format!("Bookmarked {}", target));
                                        let cfg_ref = cfg_cmd.borrow();
                                        linkding::spawn_sync(&cfg_ref.linkding_url, &cfg_ref.linkding_token);
                                    }
                                }
                                command::Command::BookmarkDel(url) => {
                                    // Look the bookmark up first: if it
                                    // was synced, its Linkding id is
                                    // needed for the remote delete.
                                    let existing = bookmark_mgr_cmd.borrow().get(&url);
                                    if bookmark_mgr_cmd.borrow_mut().delete(&url) {
                                        eprintln!("[bookmark] Removed: {}", url);
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, &format!("Bookmark removed: {}", url));
                                        let cfg_ref = cfg_cmd.borrow();
                                        linkding::spawn_sync_after_delete(
                                            &cfg_ref.linkding_url,
                                            &cfg_ref.linkding_token,
                                            existing.and_then(|b| b.linkding_id),
                                        );
                                    } else {
                                        eprintln!("[bookmark] Not bookmarked: {}", url);
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, &format!("Not bookmarked: {}", url));
                                    }
                                }
                                command::Command::Bookmarks => {
                                    // The bookmarks surface: the
                                    // palette's middle column,
                                    // filtered to bookmarks alone
                                    // (the ★-marked rendering the
                                    // open candidates already use).
                                    // Until now this command only
                                    // eprintln!ed the list to a
                                    // stderr nobody sees (Dec 29
                                    // audit). The palette stays
                                    // open in the mode; RT/Enter on
                                    // a row opens the bookmark
                                    // through the ordinary History
                                    // column machinery.
                                    let all = bookmark_mgr_cmd.borrow().all();
                                    if all.is_empty() {
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, "No bookmarks yet — bookmark-add saves the current page");
                                    } else {
                                        // "open " flips the changed
                                        // handler into the History
                                        // column, which — with the
                                        // mode set — rebuilds it
                                        // from bookmarks alone. The
                                        // mode is set AFTER the text:
                                        // set_text fires changed with
                                        // the cursor still at the
                                        // start, which the handler
                                        // reads as "still typing the
                                        // command name" — the branch
                                        // that clears this very mode
                                        // (device proof, Dec 30,
                                        // 2026: the surface never
                                        // appeared). Set the text,
                                        // park the cursor at the
                                        // end, set the mode, then
                                        // re-emit changed so the
                                        // handler re-evaluates with
                                        // the final state (the
                                        // palette_apply_confirm
                                        // pattern).
                                        e.set_text("open ");
                                        e.set_position(-1);
                                        activate_state.borrow_mut().bookmarks_only = true;
                                        let _ = e.emit_by_name::<()>("changed", &[]);
                                        {
                                            let mut st = activate_state.borrow_mut();
                                            st.selected_hist = 0;
                                            st.hist_navigated = true;
                                        }
                                        update_highlight(&activate_state, &activate_cmd_list, &activate_hist_list, cfg_cmd.borrow().gamepad_mode_enabled());
                                        show_status_toast(&status_label_cmd, &status_slot_cmd, "Bookmarks — RT/Enter opens");
                                    }
                                    keep_palette_open = true;
                                }
                                command::Command::ReloadTheme => {
                                    tm_cmd.borrow_mut().load();
                                    tm_cmd.borrow().apply_gtk_css(&noctalia_provider_cmd);
                                    load_iron_chrome_css(&iron_chrome_provider_cmd, &tm_cmd);
                                    eprintln!("Theme reloaded manually");
                                }
                                command::Command::Recolor => {
                                    if let Some(palette) = crate::recolor::NoctaliaPalette::load() {
                                        let script = crate::recolor::generate_recolor_script(&palette);
                                        wv_for_cmd.apply_recolor(&script);
                                        eprintln!("[recolor] Applied");
                                    } else {
                                        eprintln!("[recolor] No palette file found");
                                    }
                                }
                                command::Command::RecolorReload => {
                                    if let Some(palette) = crate::recolor::NoctaliaPalette::load() {
                                        let script = crate::recolor::generate_recolor_script(&palette);
                                        wv_for_cmd.apply_recolor(&script);
                                        eprintln!("[recolor] Reloaded");
                                    } else {
                                        eprintln!("[recolor] No palette file found");
                                    }
                                }
                                command::Command::CompatAdd(domain) => {
                                    compat_mgr_cmd.borrow_mut().add(&domain);
                                    let _ = compat_mgr_cmd.borrow().save();
                                    eprintln!("[compat] Added: {}", domain);
                                }
                                command::Command::CompatDel(domain) => {
                                    compat_mgr_cmd.borrow_mut().remove(&domain);
                                    let _ = compat_mgr_cmd.borrow().save();
                                    eprintln!("[compat] Removed: {}", domain);
                                }
                                command::Command::CompatList => {
                                    let list = compat_mgr_cmd.borrow();
                                    eprintln!("[compat] Domains: {:?}", list.list());
                                }
                                command::Command::OpenExternal(url) => {
                                    crate::compat::CompatList::open_external(&url);
                                }
                                command::Command::ChromiumAdd(domain) => {
                                    cef_domains_cmd.borrow_mut().add(&domain);
                                    let _ = cef_domains_cmd.borrow().save();
                                    eprintln!("[chromium] Added: {}", domain);
                                }
                                command::Command::ChromiumDel(domain) => {
                                    cef_domains_cmd.borrow_mut().remove(&domain);
                                    let _ = cef_domains_cmd.borrow().save();
                                    eprintln!("[chromium] Removed: {}", domain);
                                }
                                command::Command::ChromiumList => {
                                    let list = cef_domains_cmd.borrow();
                                    eprintln!("[chromium] Domains: {:?}", list.list());
                                }
                                command::Command::OpenChromium(url) => {
                                    let target = url.unwrap_or_else(|| wv_for_cmd.get_url());
                                    if !target.is_empty() {
                                        crate::chromium::open_external_chromium(&target);
                                    }
                                }
                                command::Command::WifiLogin => {
                                    wv_for_cmd.begin_wifi_login();
                                }
                                command::Command::InstallApp => {
                                    let target = wv_for_cmd.get_url();
                                    if !target.is_empty() {
                                        crate::webapp::hand_to_ingot(&target);
                                    }
                                }
                                command::Command::Login => {
                                    overlay_owns_focus = true;
                                    if let Some(bar) = cmd_overlay_inner.borrow_mut().take() {
                                        bar.unparent();
                                        crate::overlay_marker::release("palette");
                                    }
                                    autofill_ui::start(&overlay_cmd, browser_cmd.clone(), cfg_cmd.clone(), autofill_ui::FillMode::Login);
                                }
                                command::Command::Totp => {
                                    overlay_owns_focus = true;
                                    if let Some(bar) = cmd_overlay_inner.borrow_mut().take() {
                                        bar.unparent();
                                        crate::overlay_marker::release("palette");
                                    }
                                    autofill_ui::start(&overlay_cmd, browser_cmd.clone(), cfg_cmd.clone(), autofill_ui::FillMode::TotpOnly);
                                }
                            }
                        }
                        if !keep_palette_open {
                            if let Some(bar) = cmd_overlay_c.borrow_mut().take() {
                                bar.unparent();
                                crate::overlay_marker::release("palette");
                            }
                        }
                        // Only reclaim focus for the webview if the
                        // executed command didn't just open Settings
                        // or History — those grab their own focus
                        // immediately above, and this unconditional
                        // call was overriding that grab right back to
                        // the webview a moment later, breaking typing
                        // in either overlay's fields.
                        if !keep_palette_open && !overlay_owns_focus && settings_overlay_cmd.borrow().is_none() && history_overlay_cmd.borrow().is_none() {
                            wv_for_cmd.grab_focus();
                        }
                    });

                    let key_state = state.clone();
                    let key_cmd_list = cmd_list_widget.clone();
                    let key_hist_list = hist_list_widget.clone();
                    let key_entry = entry.clone();
                    let key_cmd_scroll = left_scroll.clone();
                    let key_hist_scroll = center_scroll.clone();
                    let key_cfg = cfg_clone.clone();

                    let entry_key_ctl = EventControllerKey::new();
                    // Capture phase, like the settings and window
                    // controllers: as a bubble-phase controller the
                    // entry consumed plain Left/Right as cursor
                    // keys before the lateral arm below could see
                    // them, so section movement only ever fired on
                    // the stick's Ctrl+Tab pair (device proof, Dec
                    // 30, 2026). Under capture every arm keeps its
                    // existing ruling — the lateral arm still
                    // Proceeds whenever the entry is non-empty, so
                    // argument-territory cursor editing is the
                    // entry's, untouched.
                    entry_key_ctl.set_propagation_phase(gtk4::PropagationPhase::Capture);
                    entry.add_controller(entry_key_ctl.clone());
                    let cmd_overlay_esc = cmd_overlay_clone.clone();
                    let wv_weak_esc = browser_ref.clone();

                    entry_key_ctl.connect_key_pressed(move |_, k, _, modifier| {
                        // Gamepad mode is read live per press
                        // (config reloaded first, the pattern the
                        // window-level hints branch uses), so the
                        // settings toggle takes effect without a
                        // restart. Every gamepad-only behaviour
                        // below is behind this flag; with it off,
                        // the handler is exactly what it was.
                        let gamepad = {
                            key_cfg.borrow_mut().reload();
                            key_cfg.borrow().gamepad_mode_enabled()
                        };
                        match k {
                            gdk::Key::Escape => {
                                if gamepad {
                                    let step = overlay_nav::back_step(
                                        &palette_back_context(&key_state, &key_entry),
                                        true,
                                    );
                                    if step != overlay_nav::BackStep::Close {
                                        palette_apply_back_step(step, &key_state, &key_entry, &key_cmd_list, &key_hist_list, gamepad);
                                        return glib::Propagation::Stop;
                                    }
                                }
                                if let Some(bar) = cmd_overlay_esc.borrow_mut().take() {
                                    bar.unparent();
                                    crate::overlay_marker::release("palette");
                                }
                                wv_weak_esc.grab_focus();
                                return glib::Propagation::Stop;
                            }
                            gdk::Key::slash if gamepad => {
                                // The Iron layer's B button: an
                                // unmodified slash. It climbs the
                                // Back ladder — except in argument
                                // territory with no navigation
                                // engaged, where a slash is text
                                // (a URL being typed) and the key
                                // must fall through to the entry.
                                let step = overlay_nav::back_step(
                                    &palette_back_context(&key_state, &key_entry),
                                    false,
                                );
                                match step {
                                    overlay_nav::BackStep::TypeText => glib::Propagation::Proceed,
                                    overlay_nav::BackStep::Close => {
                                        if let Some(bar) = cmd_overlay_esc.borrow_mut().take() {
                                            bar.unparent();
                                            crate::overlay_marker::release("palette");
                                        }
                                        wv_weak_esc.grab_focus();
                                        glib::Propagation::Stop
                                    }
                                    step => {
                                        palette_apply_back_step(step, &key_state, &key_entry, &key_cmd_list, &key_hist_list, gamepad);
                                        glib::Propagation::Stop
                                    }
                                }
                            }
                            gdk::Key::Left | gdk::Key::Right if gamepad => {
                                // Lateral section movement: with
                                // an empty entry there is no
                                // cursor to move, so Left/Right
                                // switch the active column (the
                                // Dec 29 audit: no lateral route
                                // into History existed). With
                                // text present the keys are the
                                // entry's cursor keys and fall
                                // through — overlay_nav::
                                // lateral_target rules on it.
                                let column = match key_state.borrow().active {
                                    OverlaySection::Command => overlay_nav::Column::Command,
                                    OverlaySection::History => overlay_nav::Column::History,
                                };
                                match overlay_nav::lateral_target(column, key_entry.text().is_empty(), k == gdk::Key::Right) {
                                    Some(target) => {
                                        palette_apply_section_move(target, &key_state, &key_cmd_list, &key_hist_list, &key_cmd_scroll, &key_hist_scroll, gamepad);
                                        glib::Propagation::Stop
                                    }
                                    None => glib::Propagation::Proceed,
                                }
                            }
                            gdk::Key::Tab | gdk::Key::ISO_Left_Tab
                                if gamepad && modifier.contains(gdk::ModifierType::CONTROL_MASK) =>
                            {
                                // The left stick's horizontal
                                // pair in the Iron layer:
                                // Ctrl+Tab right, Ctrl+Shift+Tab
                                // (ISO_Left_Tab) left. Same
                                // lateral ruling as the arrows.
                                let column = match key_state.borrow().active {
                                    OverlaySection::Command => overlay_nav::Column::Command,
                                    OverlaySection::History => overlay_nav::Column::History,
                                };
                                match overlay_nav::lateral_target(column, key_entry.text().is_empty(), k == gdk::Key::Tab) {
                                    Some(target) => {
                                        palette_apply_section_move(target, &key_state, &key_cmd_list, &key_hist_list, &key_cmd_scroll, &key_hist_scroll, gamepad);
                                        glib::Propagation::Stop
                                    }
                                    None => glib::Propagation::Proceed,
                                }
                            }
                            _ if is_ctrl_i(k, modifier) => {
                                // RT in the Iron layer. The
                                // confirm ruling (overlay_nav::
                                // route_ctrl_i): hints are never
                                // active while the palette is open,
                                // so with gamepad mode on this is
                                // Confirm; with it off, the key
                                // keeps its legacy meaning — the
                                // entry's own handling, which is
                                // to say nothing.
                                match overlay_nav::route_ctrl_i(gamepad, false, true) {
                                    overlay_nav::CtrlIRoute::OverlayConfirm => {
                                        palette_apply_confirm(&key_state, &key_entry, &key_cmd_list, &key_hist_list);
                                        // Consumed whether or not a
                                        // selection was engaged: RT
                                        // is a button, and with no
                                        // selection there is simply
                                        // nothing to confirm.
                                        glib::Propagation::Stop
                                    }
                                    _ => glib::Propagation::Proceed,
                                }
                            }
                            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                                let st = key_state.borrow();
                                let navigated = match st.active {
                                    OverlaySection::Command => st.cmd_navigated && st.selected_cmd >= 0,
                                    OverlaySection::History => st.hist_navigated && st.selected_hist >= 0,
                                };
                                if navigated {
                                    let action = match st.active {
                                        OverlaySection::Command => {
                                            cmd_name_at_index(&key_cmd_list, st.selected_cmd).map(|name| {
                                                if command::is_url_command(&name) {
                                                    format!("{} ", name)
                                                } else {
                                                    name
                                                }
                                            })
                                        }
                                        OverlaySection::History => {
                                            hist_url_at_index(&key_hist_list, st.selected_hist).map(|url| {
                                                let text = key_entry.text().to_string();
                                                if let Some(pos) = text.find(' ') {
                                                    format!("{} {}", &text[..pos], url)
                                                } else {
                                                    url
                                                }
                                            })
                                        }
                                    };
                                    drop(st);
                                    if let Some(new_text) = action {
                                        key_entry.set_text(&new_text);
                                        key_entry.set_position(-1);
                                        key_state.borrow_mut().cmd_navigated = false;
                                        key_state.borrow_mut().hist_navigated = false;
                                    }
                                    return glib::Propagation::Stop;
                                }
                                drop(st);
                                glib::Propagation::Proceed
                            }
                            gdk::Key::Up | gdk::Key::Home | gdk::Key::Page_Up => {
                                // The pad's up inputs in the Iron
                                // layer: the left stick sends Home,
                                // the D-pad sends PageUp. With
                                // gamepad mode off those keys keep
                                // their entry meaning (line start,
                                // page scroll) and fall through; the
                                // arrow key navigates in every mode,
                                // as it always has.
                                if !gamepad && k != gdk::Key::Up {
                                    return glib::Propagation::Proceed;
                                }
                                let mut st = key_state.borrow_mut();
                                match st.active {
                                    OverlaySection::Command => {
                                        let count = listbox_row_count(&key_cmd_list);
                                        if count > 0 {
                                            st.selected_cmd = if st.selected_cmd <= 0 { count - 1 } else { st.selected_cmd - 1 };
                                            st.cmd_navigated = true;
                                        }
                                    }
                                    OverlaySection::History => {
                                        let count = listbox_row_count(&key_hist_list);
                                        if count > 0 {
                                            st.selected_hist = if st.selected_hist <= 0 { count - 1 } else { st.selected_hist - 1 };
                                            st.hist_navigated = true;
                                        }
                                    }
                                }
                                drop(st);
                                update_highlight(&key_state, &key_cmd_list, &key_hist_list, gamepad);
                                {
                                    let st = key_state.borrow();
                                    match st.active {
                                        OverlaySection::Command => scroll_list_row_into_view(&key_cmd_scroll, &key_cmd_list, st.selected_cmd),
                                        OverlaySection::History => scroll_list_row_into_view(&key_hist_scroll, &key_hist_list, st.selected_hist),
                                    }
                                }
                                return glib::Propagation::Stop;
                            }
                            gdk::Key::Down | gdk::Key::End | gdk::Key::Page_Down => {
                                // The pad's down inputs: stick End,
                                // D-pad PageDown (see the Up arm).
                                if !gamepad && k != gdk::Key::Down {
                                    return glib::Propagation::Proceed;
                                }
                                let mut st = key_state.borrow_mut();
                                match st.active {
                                    OverlaySection::Command => {
                                        let count = listbox_row_count(&key_cmd_list);
                                        if count > 0 {
                                            st.selected_cmd = if st.selected_cmd >= count - 1 { 0 } else { st.selected_cmd + 1 };
                                            st.cmd_navigated = true;
                                        }
                                    }
                                    OverlaySection::History => {
                                        let count = listbox_row_count(&key_hist_list);
                                        if count > 0 {
                                            st.selected_hist = if st.selected_hist >= count - 1 { 0 } else { st.selected_hist + 1 };
                                            st.hist_navigated = true;
                                        }
                                    }
                                }
                                drop(st);
                                update_highlight(&key_state, &key_cmd_list, &key_hist_list, gamepad);
                                {
                                    let st = key_state.borrow();
                                    match st.active {
                                        OverlaySection::Command => scroll_list_row_into_view(&key_cmd_scroll, &key_cmd_list, st.selected_cmd),
                                        OverlaySection::History => scroll_list_row_into_view(&key_hist_scroll, &key_hist_list, st.selected_hist),
                                    }
                                }
                                return glib::Propagation::Stop;
                            }
                            gdk::Key::Tab => {
                                let st = key_state.borrow();
                                let action = match st.active {
                                    OverlaySection::Command if st.cmd_navigated && st.selected_cmd >= 0 => {
                                        if let Some(name) = cmd_name_at_index(&key_cmd_list, st.selected_cmd) {
                                            let new_text = if command::is_url_command(&name) {
                                                format!("{} ", name)
                                            } else {
                                                name.clone()
                                            };
                                            Some(new_text)
                                        } else { None }
                                    }
                                    OverlaySection::History if st.hist_navigated && st.selected_hist >= 0 => {
                                        if let Some(url) = hist_url_at_index(&key_hist_list, st.selected_hist) {
                                            let text = key_entry.text().to_string();
                                            if let Some(pos) = text.find(' ') {
                                                let cmd = &text[..pos];
                                                Some(format!("{} {}", cmd, url))
                                            } else { None }
                                        } else { None }
                                    }
                                    _ => None,
                                };
                                drop(st);
                                if let Some(new_text) = action {
                                    key_entry.set_text(&new_text);
                                    key_entry.set_position(-1);
                                }
                                return glib::Propagation::Stop;
                            }
                            gdk::Key::space => {
                                let st = key_state.borrow();
                                let action = match st.active {
                                    OverlaySection::Command if st.cmd_navigated && st.selected_cmd >= 0 => {
                                        if let Some(name) = cmd_name_at_index(&key_cmd_list, st.selected_cmd) {
                                            let new_text = if command::is_url_command(&name) {
                                                format!("{} ", name)
                                            } else {
                                                name.clone()
                                            };
                                            Some(new_text)
                                        } else { None }
                                    }
                                    OverlaySection::History if st.hist_navigated && st.selected_hist >= 0 => {
                                        if let Some(url) = hist_url_at_index(&key_hist_list, st.selected_hist) {
                                            let text = key_entry.text().to_string();
                                            if let Some(pos) = text.find(' ') {
                                                let cmd = &text[..pos];
                                                Some(format!("{} {}", cmd, url))
                                            } else { None }
                                        } else { None }
                                    }
                                    _ => None,
                                };
                                drop(st);
                                if let Some(new_text) = action {
                                    key_entry.set_text(&new_text);
                                    key_entry.set_position(-1);
                                    return glib::Propagation::Stop;
                                }
                                glib::Propagation::Proceed
                            }
                            _ => glib::Propagation::Proceed,
                        }
                    });

                    *cmd_overlay_clone.borrow_mut() = Some(full_overlay.clone());
                    overlay.add_overlay(&full_overlay);
                    // The palette owns the pad while it is up:
                    // mark it before the entry takes focus, so
                    // its text-input claim does not auto-show
                    // the OSK over it (overlay_marker).
                    crate::overlay_marker::acquire("palette");
                    entry.grab_focus();

                    return glib::Propagation::Stop;
                }
                "find" => {
                    find_overlay_clone.borrow_mut().activate(&overlay_clone, &browser_ref, cfg_clone.clone());
                    return glib::Propagation::Stop;
                }
                "settings" => {
                    open_settings(&overlay_clone, cfg_clone.clone(), &browser_ref, &settings_overlay_clone);
                    return glib::Propagation::Stop;
                }
                "wifi-login" => {
                    browser_ref.begin_wifi_login();
                    return glib::Propagation::Stop;
                }
                "install-app" => {
                    let target = browser_ref.get_url();
                    if !target.is_empty() {
                        crate::webapp::hand_to_ingot(&target);
                    }
                    return glib::Propagation::Stop;
                }
                "login" => {
                    autofill_ui::start(&overlay_clone, browser_ref.clone(), cfg_clone.clone(), autofill_ui::FillMode::Login);
                    return glib::Propagation::Stop;
                }
                "totp" => {
                    autofill_ui::start(&overlay_clone, browser_ref.clone(), cfg_clone.clone(), autofill_ui::FillMode::TotpOnly);
                    return glib::Propagation::Stop;
                }
                "reload" => {
                    browser_ref.reload();
                    return glib::Propagation::Stop;
                }
                "duplicate" => {
                    let url = browser_ref.get_url();
                    let _ = build_window(&app_clone, cfg_clone.clone(), session_mgr_clone.clone(), history_mgr_clone.clone(), bookmark_mgr_clone.clone(), Some(&url));
                    return glib::Propagation::Stop;
                }
                "new-window" => {
                    // A real new window on the home page (build_window
                    // falls back to cfg.home_page when no URL is
                    // given) — same window-creation path "duplicate"
                    // uses, minus the current page's URL.
                    let _ = build_window(&app_clone, cfg_clone.clone(), session_mgr_clone.clone(), history_mgr_clone.clone(), bookmark_mgr_clone.clone(), None);
                    return glib::Propagation::Stop;
                }
                "back" => {
                    if browser_ref.can_go_back() { browser_ref.go_back(); }
                    return glib::Propagation::Stop;
                }
                "forward" => {
                    if browser_ref.can_go_forward() { browser_ref.go_forward(); }
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }

        glib::Propagation::Proceed
    });
    // Releasing the held page-scroll key stops the continuous phase
    // the press handler armed. Releases of any other key are ignored.
    key_ctl.connect_key_released(move |_, keyval, _keycode, _modifier| {
        let mut hold = page_scroll_hold_release.borrow_mut();
        if hold.key == Some(keyval) {
            hold.stop();
        }
    });
    window.add_controller(key_ctl);

    window.present();
    // Nothing else explicitly claims keyboard focus on a fresh
    // window, so GTK's default initial-focus behavior applies —
    // which isn't guaranteed to land on the webview. Since every one
    // of Iron's keybindings (hint/find/command/insert/etc) now
    // requires the webview to actually hold focus (the capture-phase
    // gate above), an unfocused webview on launch would make ALL of
    // them silently do nothing until the user clicks into the page
    // first. Grab focus explicitly so keybindings work immediately.
    browser_watch.widget().grab_focus();
    if let Some(browser_watch_wk) = browser_watch.as_webkit() {
        // Theme-change callback, fired by the colors.json watch
        // after ThemeManager::load() has rebuilt the palette (see
        // noctalia.rs). Two surfaces bake palette colours in and so
        // cannot ride the theme CSS refresh: Iron's chrome provider
        // (accent hex in the loading bar / mode indicator CSS) and,
        // while it is showing, the welcome page's generated HTML.
        // Both regenerate here.
        let tm_cb = tm_watch.clone();
        let chrome_cb = iron_chrome_provider.clone();
        let history_cb = history_mgr.clone();
        let cfg_cb = cfg_watch.clone();
        let bookmark_cb = bookmark_mgr.clone();
        let download_cb = download_mgr.clone();
        let browser_cb = browser_watch.clone();
        let welcome_cb = welcome_active.clone();
        tm_watch.borrow_mut().set_on_change(Rc::new(move || {
            load_iron_chrome_css(&chrome_cb, &tm_cb);
            if *welcome_cb.borrow() {
                browser_cb.load_html(&welcome_html(
                    &tm_cb,
                    &history_cb,
                    &cfg_cb,
                    &bookmark_cb,
                    &download_cb,
                ));
            }
        }));
        ThemeManager::start_watch(tm_watch, browser_watch_wk, &noctalia_provider_watch, cfg_watch);
    } else {
        eprintln!("Theme watch (recolor-on-change) not available for CEF-backed tabs yet");
    }
    window
}

/// Build the welcome page's HTML from the live theme palette and
/// history store (see welcome.rs). Shared by the initial load in
/// build_window and the theme-change regeneration callback.
fn welcome_html(
    tm: &Rc<RefCell<ThemeManager>>,
    history_mgr: &Rc<RefCell<HistoryManager>>,
    cfg: &Rc<RefCell<Config>>,
    bookmark_mgr: &Rc<RefCell<BookmarkManager>>,
    download_mgr: &Rc<RefCell<DownloadManager>>,
) -> String {
    let (top, recent) = {
        let history = history_mgr.borrow();
        (history.top_sites(9), history.recent(8))
    };
    let template = cfg
        .borrow()
        .search
        .default_engine()
        .map(|e| e.template.clone())
        .unwrap_or_else(|| "https://duckduckgo.com/?q={}".to_string());
    let pinned = cfg.borrow().pinned_sites.clone();
    let bookmarks = bookmark_mgr.borrow().all();
    // Captured favicons for every host the page is about to
    // show (see favicon.rs); hosts without one get the glyph.
    let mut hosts: Vec<String> = Vec::new();
    for s in &top {
        hosts.push(s.host.clone());
    }
    for p in &pinned {
        hosts.push(crate::favicon::host_of(&p.url));
    }
    for b in &bookmarks {
        hosts.push(crate::favicon::host_of(&b.url));
    }
    for r in &recent {
        hosts.push(crate::favicon::host_of(&r.url));
    }
    let icons = crate::favicon::icon_data_uris(hosts.iter().map(|h| h.as_str()));
    let dm = download_mgr.borrow();
    let downloads = dm.recent(5);
    crate::welcome::render(
        &tm.borrow().palette(),
        &top,
        &recent,
        &template,
        &crate::welcome::WelcomeExtras {
            pinned: &pinned,
            bookmarks: &bookmarks,
            downloads: &downloads,
            icons: &icons,
        },
    )
}

fn rebuild_cmd_list(list: &ListBox, items: &[&str], selected: i32) {
    while let Some(c) = list.first_child() {
        list.remove(&c);
    }
    for (idx, item) in items.iter().enumerate() {
        let row = ListBoxRow::new();
        let h = GtkBox::new(Orientation::Horizontal, 6);
        h.set_margin_top(3);
        h.set_margin_bottom(3);
        h.set_margin_start(8);
        h.set_margin_end(8);
        let lbl = Label::new(Some(item));
        lbl.add_css_class("command-row-small");
        lbl.set_halign(Align::Start);
        h.append(&lbl);
        row.set_child(Some(&h));
        if idx as i32 == selected {
            row.add_css_class("command-selected");
        }
        list.append(&row);
    }
}

/// The `open` command's candidate list: history ∪ bookmarks for
/// `query`, merged and ranked by bookmarks::merge_open_candidates.
/// An empty query yields bookmarks first, then recent history (the
/// history store's fuzzy() falls back to recency for empty input).
fn open_candidates(
    history_mgr: &Rc<RefCell<HistoryManager>>,
    bookmark_mgr: &Rc<RefCell<BookmarkManager>>,
    query: &str,
    limit: usize,
) -> Vec<bookmarks::OpenCandidate> {
    let hist = history_mgr.borrow().fuzzy(query, limit);
    let bms = bookmark_mgr.borrow().all();
    bookmarks::merge_open_candidates(query, hist, bms, limit)
}

fn rebuild_hist_list(list: &ListBox, items: &[bookmarks::OpenCandidate], selected: i32) {
    while let Some(c) = list.first_child() {
        list.remove(&c);
    }
    for (idx, item) in items.iter().enumerate() {
        let row = ListBoxRow::new();
        // Row layout: [marker][title/url stack]. The marker label is
        // always present (empty for plain history) so
        // hist_url_at_index can navigate a fixed structure; it shows
        // ★ for bookmarks, which are also boosted in the ranking.
        let h = GtkBox::new(Orientation::Horizontal, 6);
        h.set_margin_top(3);
        h.set_margin_bottom(3);
        h.set_margin_start(8);
        h.set_margin_end(8);
        let marker_lbl = Label::new(Some(if item.is_bookmark { "★" } else { "" }));
        marker_lbl.add_css_class("command-help");
        marker_lbl.set_valign(Align::Start);
        h.append(&marker_lbl);
        let v = GtkBox::new(Orientation::Vertical, 2);
        let title = if item.title.is_empty() { &item.url } else { &item.title };
        let title_lbl = Label::new(Some(title));
        title_lbl.add_css_class("command-row-small");
        title_lbl.set_halign(Align::Start);
        v.append(&title_lbl);
        if !item.title.is_empty() && item.title != item.url {
            let url_lbl = Label::new(Some(&item.url));
            url_lbl.add_css_class("command-help");
            url_lbl.set_halign(Align::Start);
            v.append(&url_lbl);
        }
        h.append(&v);
        row.set_child(Some(&h));
        if idx as i32 == selected {
            row.add_css_class("command-selected");
        }
        list.append(&row);
    }
}

fn listbox_row_count(list: &ListBox) -> i32 {
    let mut count = 0;
    let mut child = list.first_child();
    while let Some(c) = child {
        count += 1;
        child = c.next_sibling();
    }
    count
}

fn update_highlight(state: &Rc<RefCell<OverlayState>>, cmd_list: &ListBox, hist_list: &ListBox, gamepad: bool) {
    for i in 0..listbox_row_count(cmd_list) {
        if let Some(row) = cmd_list.row_at_index(i) {
            row.remove_css_class("command-selected");
            row.remove_css_class("gamepad-nav-highlight");
        }
    }
    for i in 0..listbox_row_count(hist_list) {
        if let Some(row) = hist_list.row_at_index(i) {
            row.remove_css_class("command-selected");
            row.remove_css_class("gamepad-nav-highlight");
        }
    }
    let st = state.borrow();
    let selected_row = match st.active {
        OverlaySection::Command => cmd_list.row_at_index(st.selected_cmd),
        OverlaySection::History => hist_list.row_at_index(st.selected_hist),
    };
    if let Some(row) = selected_row {
        row.add_css_class("command-selected");
        // Gamepad mode adds its own unmistakable marker on top of
        // the standard selection (accent left bar + bold, from
        // Iron's chrome CSS) — at handheld distance the plain
        // selection tint alone is too easy to lose.
        if gamepad {
            row.add_css_class("gamepad-nav-highlight");
        }
    }
}

/// Whether `widget` is, or sits inside, a GtkPopover. Used to
/// leave key events to a dropdown popover GTK is driving: while
/// one is open, the focused widget lives inside it, and GTK's own
/// handling (arrows, Enter, Escape-to-close) must run unimpeded.
pub(crate) fn widget_in_popover(widget: &gtk4::Widget) -> bool {
    let mut cur = Some(widget.clone());
    while let Some(w) = cur {
        if w.downcast_ref::<gtk4::Popover>().is_some() {
            return true;
        }
        cur = w.parent();
    }
    false
}

/// Whether a key event is the Iron layer's RT button: Ctrl+I
/// with exactly Ctrl held (the same exact-modifier rule config
/// bindings use, masked down to the four nameable modifiers so
/// lock-key state can't pollute the comparison).
pub(crate) fn is_ctrl_i(key: gdk::Key, state: gdk::ModifierType) -> bool {
    const RELEVANT: gdk::ModifierType = gdk::ModifierType::SHIFT_MASK
        .union(gdk::ModifierType::CONTROL_MASK)
        .union(gdk::ModifierType::ALT_MASK)
        .union(gdk::ModifierType::META_MASK);
    key == gdk::Key::i && (state & RELEVANT) == gdk::ModifierType::CONTROL_MASK
}

/// Scroll a list column just enough that row `idx` is visible.
/// The highlight can otherwise walk off the bottom of a long
/// list while the user keeps pressing Down.
fn scroll_list_row_into_view(scroll: &ScrolledWindow, list: &ListBox, idx: i32) {
    if idx < 0 {
        return;
    }
    let Some(row) = list.row_at_index(idx) else { return };
    if row.height() <= 0 {
        return; // not laid out yet; the adjustment would be noise
    }
    let Some(pt) = row.compute_point(list, &gtk4::graphene::Point::new(0.0, 0.0)) else {
        return;
    };
    let y = pt.y() as f64;
    let h = row.height() as f64;
    let adj = scroll.vadjustment();
    let page = adj.page_size();
    let cur = adj.value();
    if y < cur {
        adj.set_value(y);
    } else if y + h > cur + page {
        adj.set_value(y + h - page);
    }
}

/// Show a transient confirmation on the status toast (see the
/// widget's creation in build_window): set the text, show the
/// label, and arm the hide timer, replacing any pending one so
/// back-to-back messages never stack timers.
fn show_status_toast(
    label: &Label,
    slot: &Rc<RefCell<Option<glib::SourceId>>>,
    text: &str,
) {
    label.set_text(text);
    label.set_visible(true);
    if let Some(id) = slot.borrow_mut().take() {
        id.remove();
    }
    let label_c = label.clone();
    let slot_c = slot.clone();
    let id = glib::timeout_add_local(std::time::Duration::from_millis(2800), move || {
        label_c.set_visible(false);
        *slot_c.borrow_mut() = None;
        glib::ControlFlow::Break
    });
    *slot.borrow_mut() = Some(id);
}

/// Apply a lateral section move in the palette (Left/Right, or
/// the stick's Ctrl+Tab pair): activate the target column,
/// seeding its highlight on the first row when none is engaged
/// — a column you just switched to should never be blind.
fn palette_apply_section_move(
    target: overlay_nav::Column,
    state: &Rc<RefCell<OverlayState>>,
    cmd_list: &ListBox,
    hist_list: &ListBox,
    cmd_scroll: &ScrolledWindow,
    hist_scroll: &ScrolledWindow,
    gamepad: bool,
) {
    {
        let mut st = state.borrow_mut();
        match target {
            overlay_nav::Column::Command => {
                st.active = OverlaySection::Command;
                if st.selected_cmd < 0 && listbox_row_count(cmd_list) > 0 {
                    st.selected_cmd = 0;
                    st.cmd_navigated = true;
                }
            }
            overlay_nav::Column::History => {
                st.active = OverlaySection::History;
                if st.selected_hist < 0 && listbox_row_count(hist_list) > 0 {
                    st.selected_hist = 0;
                    st.hist_navigated = true;
                }
            }
        }
    }
    update_highlight(state, cmd_list, hist_list, gamepad);
    let st = state.borrow();
    match st.active {
        OverlaySection::Command => {
            scroll_list_row_into_view(cmd_scroll, cmd_list, st.selected_cmd)
        }
        OverlaySection::History => {
            scroll_list_row_into_view(hist_scroll, hist_list, st.selected_hist)
        }
    }
}

/// The palette state the gamepad Back ladder reads, computed
/// from the live overlay state and entry contents.
fn palette_back_context(state: &Rc<RefCell<OverlayState>>, entry: &Entry) -> overlay_nav::BackContext {
    let st = state.borrow();
    let text = entry.text().to_string();
    let cursor = entry.position();
    let in_argument = text
        .find(' ')
        .map_or(false, |pos| cursor as usize > pos);
    let (column, navigated) = match st.active {
        OverlaySection::Command => (
            overlay_nav::Column::Command,
            st.cmd_navigated && st.selected_cmd >= 0,
        ),
        OverlaySection::History => (
            overlay_nav::Column::History,
            st.hist_navigated && st.selected_hist >= 0,
        ),
    };
    overlay_nav::BackContext {
        column,
        navigated,
        has_filter: !text.is_empty(),
        in_argument,
    }
}

/// Apply one step of the gamepad Back ladder in the palette.
/// `Close` is the caller's job (it owns the overlay handle);
/// `TypeText` never reaches here (the caller lets the key
/// through as text instead).
fn palette_apply_back_step(
    step: overlay_nav::BackStep,
    state: &Rc<RefCell<OverlayState>>,
    entry: &Entry,
    cmd_list: &ListBox,
    hist_list: &ListBox,
    gamepad: bool,
) {
    match step {
        overlay_nav::BackStep::ToCommandColumn => {
            let text = entry.text().to_string();
            let cmd_word = text.split(' ').next().unwrap_or("").to_string();
            entry.set_text(&cmd_word);
            entry.set_position(-1);
            // set_text fired the changed handler, which rebuilt
            // the command list around the bare word and reset the
            // selection; restore the selection onto the command
            // we came from.
            let mut idx = -1;
            for i in 0..listbox_row_count(cmd_list) {
                if cmd_name_at_index(cmd_list, i).as_deref() == Some(cmd_word.as_str()) {
                    idx = i;
                    break;
                }
            }
            {
                let mut st = state.borrow_mut();
                st.active = OverlaySection::Command;
                st.selected_cmd = idx;
                st.cmd_navigated = idx >= 0;
                st.selected_hist = -1;
                st.hist_navigated = false;
            }
            update_highlight(state, cmd_list, hist_list, gamepad);
        }
        overlay_nav::BackStep::Deselect => {
            {
                let mut st = state.borrow_mut();
                match st.active {
                    OverlaySection::Command => {
                        st.selected_cmd = -1;
                        st.cmd_navigated = false;
                    }
                    OverlaySection::History => {
                        st.selected_hist = -1;
                        st.hist_navigated = false;
                    }
                }
            }
            update_highlight(state, cmd_list, hist_list, gamepad);
        }
        overlay_nav::BackStep::ClearFilter => {
            // The changed handler rebuilds both lists in full and
            // resets the navigation state.
            entry.set_text("");
            entry.set_position(0);
        }
        overlay_nav::BackStep::Close | overlay_nav::BackStep::TypeText => {}
    }
}

/// Apply gamepad Confirm (RT) in the palette. Returns true when
/// the press was consumed. Populate outcomes only rewrite the
/// entry; Execute outcomes also emit the entry's activate signal
/// so the command runs through the exact path a keyboard Enter
/// takes (the activate handler's own navigation guard sees the
/// flags already reset — set_text's changed handler cleared
/// them, and we clear them again here in case the text was
/// already identical and no changed signal fired).
fn palette_apply_confirm(
    state: &Rc<RefCell<OverlayState>>,
    entry: &Entry,
    cmd_list: &ListBox,
    hist_list: &ListBox,
) -> bool {
    let (new_text, execute) = {
        let st = state.borrow();
        match st.active {
            OverlaySection::Command => {
                let navigated = st.cmd_navigated && st.selected_cmd >= 0;
                let Some(name) = (if navigated {
                    cmd_name_at_index(cmd_list, st.selected_cmd)
                } else {
                    None
                }) else {
                    return false;
                };
                match overlay_nav::confirm_outcome(
                    overlay_nav::Column::Command,
                    overlay_nav::command_kind(&name),
                    navigated,
                ) {
                    overlay_nav::ConfirmOutcome::Populate => (format!("{} ", name), false),
                    overlay_nav::ConfirmOutcome::Execute => (name, true),
                    _ => return false,
                }
            }
            OverlaySection::History => {
                let navigated = st.hist_navigated && st.selected_hist >= 0;
                match overlay_nav::confirm_outcome(
                    overlay_nav::Column::History,
                    overlay_nav::CommandKind::NoArg,
                    navigated,
                ) {
                    overlay_nav::ConfirmOutcome::PopulateAndExecute => {
                        let Some(url) = hist_url_at_index(hist_list, st.selected_hist) else {
                            return false;
                        };
                        let text = entry.text().to_string();
                        let new_text = if let Some(pos) = text.find(' ') {
                            format!("{} {}", &text[..pos], url)
                        } else {
                            url
                        };
                        (new_text, true)
                    }
                    _ => return false,
                }
            }
        }
    };
    entry.set_text(&new_text);
    entry.set_position(-1);
    // The palette's changed handler picks the active column
    // from the cursor position, but it ran during set_text —
    // with the cursor still at its pre-populate spot (the start
    // of the entry, typically) — so a programmatic populate of
    // a URL command ("open ") leaves the Commands column active
    // instead of advancing into History. Typed input doesn't
    // hit this: typing the space moves the cursor first. (The
    // legacy Enter populate has the same quirk and keeps it;
    // this is the gamepad path.) Re-emit changed now that the
    // cursor sits at the end, so the handler re-evaluates the
    // column with the final text and cursor.
    let _ = entry.emit_by_name::<()>("changed", &[]);
    {
        let mut st = state.borrow_mut();
        st.cmd_navigated = false;
        st.hist_navigated = false;
    }
    if execute {
        let _ = entry.emit_by_name::<()>("activate", &[]);
    }
    true
}

fn cmd_name_at_index(list: &ListBox, idx: i32) -> Option<String> {
    let row = list.row_at_index(idx)?;
    let child = row.child()?;
    let hbox = child.downcast_ref::<GtkBox>()?;
    let first_widget = hbox.first_child()?;
    let lbl = first_widget.downcast_ref::<Label>()?;
    Some(lbl.text().to_string())
}

fn hist_url_at_index(list: &ListBox, idx: i32) -> Option<String> {
    let row = list.row_at_index(idx)?;
    let child = row.child()?;
    let hbox = child.downcast_ref::<GtkBox>()?;
    // Row layout is [marker label][title/url vbox] — see
    // rebuild_hist_list. The URL lives in the vbox: in its second
    // label when one exists, else in the title label itself.
    let marker = hbox.first_child()?;
    let vbox_widget = marker.next_sibling()?;
    let vbox = vbox_widget.downcast_ref::<GtkBox>()?;
    let first_widget = vbox.first_child()?;
    let first_lbl = first_widget.downcast_ref::<Label>()?;
    if let Some(second_widget) = first_lbl.next_sibling() {
        if let Some(second_lbl) = second_widget.downcast_ref::<Label>() {
            return Some(second_lbl.text().to_string());
        }
    }
    Some(first_lbl.text().to_string())
}

fn show_history_overlay(
    overlay: &Overlay,
    history_mgr: Rc<RefCell<HistoryManager>>,
    browser: crate::engine::Browser,
    cfg: Rc<RefCell<Config>>,
    history_overlay: Rc<RefCell<Option<GtkBox>>>,
) -> GtkBox {
    let full = GtkBox::new(Orientation::Vertical, 0);
    full.add_css_class("command-overlay");
    full.set_halign(Align::Fill);
    full.set_valign(Align::Fill);
    full.set_focusable(true);

    let title = Label::new(Some("History"));
    title.add_css_class("title-1");
    title.set_margin_top(24);
    title.set_margin_start(80);
    title.set_margin_end(80);
    title.set_halign(Align::Start);
    full.append(&title);

    let scroll = ScrolledWindow::builder().vexpand(true).build();
    let list = ListBox::new();
    list.set_selection_mode(SelectionMode::None);

    let items = history_mgr.borrow().all();
    let mut urls: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        urls.push(item.url.clone());
        let row = ListBoxRow::new();
        let v = GtkBox::new(Orientation::Vertical, 2);
        v.set_margin_top(4);
        v.set_margin_bottom(4);
        v.set_margin_start(12);
        v.set_margin_end(12);
        let disp = if item.title.is_empty() { &item.url } else { &item.title };
        let title_lbl = Label::new(Some(disp));
        title_lbl.add_css_class("command-row-small");
        title_lbl.set_halign(Align::Start);
        v.append(&title_lbl);
        if !item.title.is_empty() && item.title != item.url {
            let url_lbl = Label::new(Some(&item.url));
            url_lbl.add_css_class("command-help");
            url_lbl.set_halign(Align::Start);
            v.append(&url_lbl);
        }
        row.set_child(Some(&v));
        list.append(&row);
    }

    scroll.set_child(Some(&list));
    full.append(&scroll);

    // Gamepad navigation (docs/gamepad-mode.md): the overlay was
    // pure display — no selection at all. In gamepad mode it gets
    // the shared ColumnNav model: Up/Down move the highlight,
    // Confirm (Enter or RT) loads the highlighted URL and
    // closes. Escape stays with the window-level handler, which
    // closes the overlay in both modes. With gamepad mode off
    // this controller passes every key through untouched.
    let nav = Rc::new(RefCell::new(overlay_nav::ColumnNav::new(urls.len())));
    let urls = Rc::new(urls);
    let key_ctl = EventControllerKey::new();
    key_ctl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    full.add_controller(key_ctl.clone());
    let nav_list = list.clone();
    let nav_scroll = scroll.clone();
    let cfg_keys = cfg.clone();
    key_ctl.connect_key_pressed(move |_, keyval, _, modifier| {
        if !cfg_keys.borrow().gamepad_mode_enabled() {
            return glib::Propagation::Proceed;
        }
        let apply_highlight = |sel: Option<usize>| {
            for i in 0..listbox_row_count(&nav_list) {
                if let Some(row) = nav_list.row_at_index(i) {
                    row.remove_css_class("command-selected");
                    row.remove_css_class("gamepad-nav-highlight");
                }
            }
            if let Some(idx) = sel {
                if let Some(row) = nav_list.row_at_index(idx as i32) {
                    row.add_css_class("command-selected");
                    row.add_css_class("gamepad-nav-highlight");
                }
                scroll_list_row_into_view(&nav_scroll, &nav_list, idx as i32);
            }
        };
        match keyval {
            // Arrows, plus the pad's vertical inputs in the Iron
            // layer: left stick Home/End, D-pad PageUp/PageDown.
            gdk::Key::Up | gdk::Key::Home | gdk::Key::Page_Up => {
                let sel = nav.borrow_mut().move_up();
                apply_highlight(sel);
                glib::Propagation::Stop
            }
            gdk::Key::Down | gdk::Key::End | gdk::Key::Page_Down => {
                let sel = nav.borrow_mut().move_down();
                apply_highlight(sel);
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                if let Some(idx) = nav.borrow().selected() {
                    if let Some(url) = urls.get(idx) {
                        if let Some(box_widget) = history_overlay.borrow_mut().take() {
                            box_widget.unparent();
                        }
                        browser.load_uri(url);
                        browser.grab_focus();
                    }
                }
                glib::Propagation::Stop
            }
            _ if is_ctrl_i(keyval, modifier) => {
                // RT. The gate at the top already established
                // gamepad mode, and no hint session can be active
                // over this overlay, so route_ctrl_i's ruling is
                // OverlayConfirm — the same action as Enter.
                if let Some(idx) = nav.borrow().selected() {
                    if let Some(url) = urls.get(idx) {
                        if let Some(box_widget) = history_overlay.borrow_mut().take() {
                            box_widget.unparent();
                        }
                        browser.load_uri(url);
                        browser.grab_focus();
                    }
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });

    let esc_hint = Label::new(Some(if cfg.borrow().gamepad_mode_enabled() {
        "↑/↓ navigate · RT/Enter open · Esc close"
    } else {
        "Press Escape to close"
    }));
    esc_hint.add_css_class("caption");
    esc_hint.add_css_class("command-help");
    esc_hint.set_margin_bottom(12);
    full.append(&esc_hint);

    overlay.add_overlay(&full);
    full
}

fn ensure_local_desktop_file() -> Result<std::path::PathBuf, std::io::Error> {
    let local_apps = dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".to_string())))
        .join("applications");

    std::fs::create_dir_all(&local_apps)?;

    let dest = local_apps.join("org.blueak.iron.desktop");
    if dest.exists() {
        return Ok(dest);
    }

    let candidates = [
        std::path::PathBuf::from("/usr/share/applications/org.blueak.iron.desktop"),
        std::path::PathBuf::from("/usr/local/share/applications/org.blueak.iron.desktop"),
    ];
    for src in candidates {
        if src.exists() {
            std::fs::copy(&src, &dest)?;
            return Ok(dest);
        }
    }

    let exec_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "iron".to_string());
    let desktop_content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Iron\n\
         Comment=GTK4 keyboard-driven web browser for BlueAK\n\
         Exec={exec_path} %u\n\
         Icon=org.blueak.iron\n\
         Categories=Network;WebBrowser;\n\
         MimeType=text/html;text/xml;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;\n\
         StartupNotify=true\n\
         Terminal=false\n\
         NoDisplay=false\n"
    );
    std::fs::write(&dest, &desktop_content)?;
    Ok(dest)
}