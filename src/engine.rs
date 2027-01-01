//! Unifies `WebKitBrowserWrapper` and (feature = "cef") `CefBrowserWrapper`
//! behind one type so `main.rs` can hold either without branching at
//! every call site. WebKit remains the default for every site; CEF is
//! only used for a domain in `engine_domains::CefDomainList`.
//!
//! Deliberately a thin delegator, not a trait object — Iron's hot path
//! (the capture-phase key handler in main.rs) calls these methods a lot,
//! and a plain enum match costs nothing extra over calling
//! WebKitBrowserWrapper directly today.
//!
//! Feature-parity note: everything WebKit-only in main.rs today (hints,
//! find-in-page DOM interaction, the download-manager hookup, the
//! input-mode bridge, recolor) is NOT yet mirrored on the Cef side —
//! see the TODOs in cef_browser.rs. A CEF-engine tab currently gets
//! basic navigation (load/back/forward/reload/JS-exec) and nothing
//! else; that's the honest state of "hybrid" as of this pass, not a
//! finished feature-matched second engine.

use gtk4::Widget;
use gtk4::prelude::WidgetExt;

use crate::webkit_browser::WebKitBrowserWrapper;
#[cfg(feature = "cef")]
use crate::cef_browser::CefBrowserWrapper;
use crate::engine_domains::CefDomainList;

#[derive(Clone)]
pub enum Browser {
    WebKit(WebKitBrowserWrapper),
    #[cfg(feature = "cef")]
    Cef(CefBrowserWrapper),
}

impl Browser {
    /// Picks the engine for `url` by checking the CEF domain list, and
    /// constructs the corresponding wrapper. Falls back to WebKit if
    /// the `cef` feature wasn't compiled in, even if the domain list
    /// says otherwise — logs once so that's not silently confusing.
    pub fn open(
        url: &str,
        network_session: Option<&webkit6::NetworkSession>,
        color_scheme: Option<&str>,
        cef_domains: &CefDomainList,
    ) -> Result<Self, String> {
        if cef_domains.matches(url) {
            #[cfg(feature = "cef")]
            {
                return CefBrowserWrapper::new(url).map(Browser::Cef);
            }
            #[cfg(not(feature = "cef"))]
            {
                eprintln!(
                    "[engine] {} is in the CEF domain list but this build has no `cef` feature — using WebKit",
                    url
                );
            }
        }
        WebKitBrowserWrapper::new(None, url, true, network_session, color_scheme).map(Browser::WebKit)
    }

    pub fn widget(&self) -> &Widget {
        match self {
            Browser::WebKit(w) => &w.widget,
            #[cfg(feature = "cef")]
            Browser::Cef(c) => &c.widget,
        }
    }

    pub fn load_uri(&self, url: &str) {
        match self {
            Browser::WebKit(w) => w.load_uri(url),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.load_uri(url),
        }
    }

    pub fn reload(&self) {
        match self {
            Browser::WebKit(w) => w.reload(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.reload(),
        }
    }

    pub fn go_back(&self) {
        match self {
            Browser::WebKit(w) => w.go_back(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.go_back(),
        }
    }

    pub fn go_forward(&self) {
        match self {
            Browser::WebKit(w) => w.go_forward(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.go_forward(),
        }
    }

    pub fn can_go_back(&self) -> bool {
        match self {
            Browser::WebKit(w) => w.can_go_back(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.can_go_back(),
        }
    }

    pub fn can_go_forward(&self) -> bool {
        match self {
            Browser::WebKit(w) => w.can_go_forward(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.can_go_forward(),
        }
    }

    pub fn get_url(&self) -> String {
        match self {
            Browser::WebKit(w) => w.get_url(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.get_url(),
        }
    }

    pub fn get_title(&self) -> String {
        match self {
            Browser::WebKit(w) => w.get_title(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.get_title(),
        }
    }

    pub fn is_loading(&self) -> bool {
        match self {
            Browser::WebKit(w) => w.is_loading(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.is_loading(),
        }
    }

    pub fn execute_js(&self, script: &str) {
        match self {
            Browser::WebKit(w) => w.execute_js(script),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.execute_js(script),
        }
    }

    /// JS evaluation with a string result. WebKit only today: the
    /// CEF wrapper's JS-exec is fire-and-forget, so a CEF tab gets
    /// an honest error instead of a silent no-op (callers like
    /// autofill surface it rather than pretending they ran).
    pub fn execute_js_with_result<F: FnOnce(Result<String, String>) + 'static>(
        &self,
        script: &str,
        done: F,
    ) {
        match self {
            Browser::WebKit(w) => w.execute_js_with_result(script, done),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => done(Err(
                "This is a Chromium-engine tab, and this feature works in WebKit tabs only for now."
                    .to_string(),
            )),
        }
    }

    pub fn is_webkit(&self) -> bool {
        self.as_webkit().is_some()
    }

    /// `None` for a Cef-backed tab — WebKit-only concept.
    pub fn as_webkit(&self) -> Option<&WebKitBrowserWrapper> {
        match self {
            Browser::WebKit(w) => Some(w),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => None,
        }
    }

    // --- Methods below only have a real implementation on WebKit today.
    // A Cef-backed tab silently no-ops them (documented per-method) so
    // main.rs's call sites don't need to branch on engine type. This is
    // a real functionality gap, not an oversight: hooking these up on
    // the CEF side is exactly the next slice of work once basic CEF
    // navigation is confirmed working, not before.

    pub fn network_session(&self) -> Option<webkit6::NetworkSession> {
        match self {
            Browser::WebKit(w) => w.network_session(),
            // No CEF equivalent wired yet — DownloadManager::attach will
            // fall back to session_mgr's session for a Cef tab, meaning
            // downloads started from a CEF-rendered page won't be
            // captured by Iron's download manager until this is wired.
            #[cfg(feature = "cef")]
            Browser::Cef(_) => None,
        }
    }

    pub fn connect_progress<F: Fn(f64, bool) + 'static>(&self, on_progress: F) {
        match self {
            Browser::WebKit(w) => w.connect_progress(on_progress),
            // No progress signal from CEF yet — the loading bar simply
            // never appears for a CEF tab. TODO: CEF's LoadHandler
            // (OnLoadingProgressChange isn't in upstream CEF; approximate
            // via OnLoadStart/OnLoadEnd on the ImplClient's LoadHandler).
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn connect_navigation<F: Fn(String, Option<String>) + 'static>(&self, on_navigate: F) {
        match self {
            Browser::WebKit(w) => w.connect_navigation(on_navigate),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn connect_title_changed<F: Fn(String, String) + 'static>(&self, on_title_changed: F) {
        match self {
            Browser::WebKit(w) => w.connect_title_changed(on_title_changed),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn setup_file_chooser(&self, parent_window: gtk4::Window) {
        match self {
            Browser::WebKit(w) => w.setup_file_chooser(parent_window),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn setup_input_mode_bridge<F: Fn(&str) + 'static>(&self, on_message: F) {
        match self {
            Browser::WebKit(w) => w.setup_input_mode_bridge(on_message),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn setup_new_window_handler<F: Fn(String) + 'static>(&self, on_new_window: F) {
        match self {
            Browser::WebKit(w) => w.setup_new_window_handler(on_new_window),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::setup_load_failure_recovery`.
    pub fn setup_load_failure_recovery(&self) {
        match self {
            Browser::WebKit(w) => w.setup_load_failure_recovery(),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::arm_search_fallback`. The
    /// CEF arm is a no-op: the fallback is a WebKit-engine
    /// behaviour today (the default build), and CEF's load
    /// error path would need its own wiring in cef_browser.rs.
    pub fn arm_search_fallback(&self, resolved_url: &str, search_url: &str) {
        match self {
            Browser::WebKit(w) => w.arm_search_fallback(resolved_url, search_url),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::setup_favicon_capture`. The
    /// CEF arm is a no-op: favicon capture is a WebKit-engine
    /// behaviour (the welcome page only renders there).
    pub fn setup_favicon_capture(&self) {
        match self {
            Browser::WebKit(w) => w.setup_favicon_capture(),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::setup_welcome_bridge`. The
    /// CEF arm is a no-op for the same reason.
    pub fn setup_welcome_bridge<F: Fn(&str) + 'static>(&self, on_message: F) {
        match self {
            Browser::WebKit(w) => w.setup_welcome_bridge(on_message),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// Load Iron-generated HTML (the welcome page) into the view.
    /// WebKit only: a CEF tab is never the initial page of a window
    /// (engine selection only routes listed domains there), so the
    /// CEF arm is a logged no-op rather than a silent one.
    pub fn load_html(&self, content: &str) {
        match self {
            Browser::WebKit(w) => w.load_html(content),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {
                eprintln!("[engine] load_html is not available on CEF tabs yet");
            }
        }
    }

    /// Start a captive-portal login (see portal.rs). Both engines
    /// can load the plain-HTTP probe; the TLS proceed prompt is
    /// WebKit-only (wired by `setup_portal_support`).
    pub fn begin_wifi_login(&self) {
        match self {
            Browser::WebKit(w) => w.begin_portal_login(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.load_uri(crate::portal::PROBE_URL),
        }
    }

    /// Wire the portal TLS proceed prompt (see
    /// `WebKitBrowserWrapper::setup_portal_tls_prompt`).
    pub fn setup_portal_support(&self, parent: gtk4::Window) {
        match self {
            Browser::WebKit(w) => w.setup_portal_tls_prompt(parent),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::setup_navigation_guard`. No Cef
    /// equivalent: a Cef-backed tab only exists in a build that has
    /// the in-process engine, where listed domains never need the
    /// external handoff the guard exists to perform.
    pub fn setup_navigation_guard<F: Fn(&str) -> bool + 'static>(&self, guard: F) {
        match self {
            Browser::WebKit(w) => w.setup_navigation_guard(guard),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    /// See `WebKitBrowserWrapper::setup_hint_bridge`. Hints are
    /// WebKit-only today (see the feature-parity note at the top of
    /// this file), so there is nothing to wire on the Cef side.
    pub fn setup_hint_bridge<F: Fn() + 'static>(&self, on_done: F) {
        match self {
            Browser::WebKit(w) => w.setup_hint_bridge(on_done),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn apply_recolor(&self, script: &str) {
        match self {
            Browser::WebKit(w) => w.apply_recolor(script),
            // Recolor injects a WebKit-specific stylesheet script; no
            // CEF equivalent wired yet.
            #[cfg(feature = "cef")]
            Browser::Cef(_) => {}
        }
    }

    pub fn grab_focus(&self) {
        self.widget().grab_focus();
    }

    pub fn find(&self, text: &str, forward: bool, case_sensitive: bool) {
        match self {
            Browser::WebKit(w) => w.find(text, forward, case_sensitive),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.find(text, forward, case_sensitive),
        }
    }

    pub fn stop_finding(&self) {
        match self {
            Browser::WebKit(w) => w.stop_finding(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.stop_finding(),
        }
    }

    pub fn search_next(&self) {
        match self {
            Browser::WebKit(w) => w.search_next(),
            #[cfg(feature = "cef")]
            Browser::Cef(c) => c.search_next(),
        }
    }
}
