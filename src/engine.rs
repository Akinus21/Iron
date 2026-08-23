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

    /// `None` for a Cef-backed tab — WebKit-only concept.
    pub fn as_webkit(&self) -> Option<&WebKitBrowserWrapper> {
        match self {
            Browser::WebKit(w) => Some(w),
            #[cfg(feature = "cef")]
            Browser::Cef(_) => None,
        }
    }
}
