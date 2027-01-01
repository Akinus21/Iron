use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use webkit6::{NetworkSession, WebsiteDataTypes};

/// Manages the browser's persistent session state for WebKit2GTK:
/// - isolated data/cache directory under ~/.local/share/iron/
/// - cookie persistence via WebKit's native cookie manager
/// - site-data clearing (:clear-site-data / :csd)
/// - incognito mode (ephemeral NetworkSession, no cookies/history)
pub struct SessionManager {
    data_dir: PathBuf,
    cache_dir: PathBuf,
    network_session: NetworkSession,
    pub incognito: bool,
}

impl SessionManager {
    /// Create a `SessionManager` pointing at standard XDG paths.
    ///
    /// Data lives under  `~/.local/share/iron/session/`
    /// Cache lives under `~/.cache/iron/`
    pub fn new() -> Self {
        let data_dir = dirs::data_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join("iron")
            .join("session");

        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join("iron");

        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&cache_dir);

        let data_dir_str = data_dir.to_str().map(|s| s.to_string());
        let cache_dir_str = cache_dir.to_str().map(|s| s.to_string());

        let network_session = NetworkSession::new(
            data_dir_str.as_deref(),
            cache_dir_str.as_deref(),
        );
        // Note: persistent credential storage requires a running secret service
        // (e.g. gnome-keyring). If unavailable, WebKit logs a harmless warning.
        // We leave it enabled so HTTP auth and form passwords are remembered.

        // Explicitly configure persistent (SQLite-backed) cookie storage.
        // NetworkSession::new() above already points the WebsiteDataManager
        // at real on-disk directories, which covers most data types (local
        // storage, IndexedDB, service workers, disk cache) — but cookies
        // have historically been a separately-opt-in persistence knob in
        // WebKitGTK (this was a hard requirement in the older WebKit2GTK
        // 4.x WebContext/CookieManager API), and this is the single most
        // likely reason "stay logged in" wasn't working: cookies from
        // web apps were probably being kept in memory only and discarded
        // on process exit, even though the on-disk data_dir was correctly
        // configured for everything else.
        //
        // NOTE: could not compile-verify this against the real webkit6
        // crate in this sandbox (no system WebKitGTK/GTK4 dev libraries
        // available to build against) — the CookieManager API shape is
        // carried over from WebKit2GTK 4.x with high confidence, but
        // verify this compiles against your actual webkit6 = "0.6"
        // version before relying on it.
        // Favicons are opt-in in WebKitGTK 6: without this the
        // WebsiteDataManager has no favicon database and
        // WebView::favicon() stays None forever (device-proven
        // on the Ally, Jan 1 2027: database None and no icon
        // until enabled). The welcome page captures view
        // favicons into Iron's own per-host store (favicon.rs),
        // which needs the database on.
        if let Some(wdm) = network_session.website_data_manager() {
            wdm.set_favicons_enabled(true);
        }

        if let Some(cookie_manager) = network_session.cookie_manager() {
            let cookie_db_path = data_dir.join("cookies.sqlite");
            cookie_manager.set_persistent_storage(
                cookie_db_path.to_str().unwrap_or("cookies.sqlite"),
                webkit6::CookiePersistentStorage::Sqlite,
            );
        } else {
            eprintln!("[session] No cookie manager available — cookies may not persist across restarts");
        }

        SessionManager {
            data_dir,
            cache_dir,
            network_session,
            incognito: false,
        }
    }

    /// Switch to incognito mode. Must be called *before* WebView creation.
    pub fn set_incognito(&mut self, enabled: bool) {
        self.incognito = enabled;
    }

    /// Ensure session directories exist.
    pub fn ensure_directories(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.cache_dir)?;
        Ok(())
    }

    /// Access the underlying `NetworkSession` (for WebView creation).
    pub fn network_session(&self) -> &NetworkSession {
        &self.network_session
    }

    /// Clone the underlying `NetworkSession` (cheap GObject ref-count clone).
    pub fn network_session_clone(&self) -> NetworkSession {
        self.network_session.clone()
    }

    /// Clear all site data (cookies, local storage, disk cache, etc.)
    /// This is what `:clear-site-data` / `:csd` invokes.
    pub fn clear_all_site_data(&self, _browser: &crate::webkit_browser::WebKitBrowserWrapper) {
        let manager = self.network_session.website_data_manager();
        if let Some(ref manager) = manager {
            let types = WebsiteDataTypes::ALL;
            let timespan = glib::TimeSpan::from_seconds(0);
            manager.clear(
                types,
                timespan,
                None::<&gio::Cancellable>,
                |result| {
                    match result {
                        Ok(()) => eprintln!("All site data cleared successfully"),
                        Err(e) => eprintln!("Failed to clear site data: {}", e),
                    }
                },
            );
            eprintln!("Clearing all site data...");
        } else {
            eprintln!("No website data manager available");
        }
    }

    /// Clear cookies only (useful for "log out everywhere" feel).
    pub fn clear_cookies(&self, _browser: &crate::webkit_browser::WebKitBrowserWrapper) {
        let manager = self.network_session.website_data_manager();
        if let Some(ref manager) = manager {
            let types = WebsiteDataTypes::COOKIES;
            let timespan = glib::TimeSpan::from_seconds(0);
            manager.clear(
                types,
                timespan,
                None::<&gio::Cancellable>,
                |result| {
                    match result {
                        Ok(()) => eprintln!("Cookies cleared successfully"),
                        Err(e) => eprintln!("Failed to clear cookies: {}", e),
                    }
                },
            );
            eprintln!("Clearing cookies...");
        } else {
            eprintln!("No website data manager available");
        }
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Create an `Rc<RefCell<SessionManager>>` that survives for the process lifetime.
pub fn build_session_mgr() -> Rc<RefCell<SessionManager>> {
    Rc::new(RefCell::new(SessionManager::new()))
}
