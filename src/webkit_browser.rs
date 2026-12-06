use glib::object::Cast;
use gtk4::prelude::*;
use gtk4::{Widget, EventControllerKey};
use std::cell::RefCell;
use std::rc::Rc;
use webkit6::{WebView, UserContentManager, UserStyleSheet, UserContentInjectedFrames, UserStyleLevel, NetworkSession, Settings, UserScript, UserScriptInjectionTime};
use webkit6::prelude::WebViewExt;

#[derive(Clone)]
pub struct WebKitBrowserWrapper {
    pub widget: Widget,
    web_view: WebView,
    url: Rc<RefCell<String>>,
    title: Rc<RefCell<String>>,
    is_loading: Rc<RefCell<bool>>,
}

impl WebKitBrowserWrapper {
    pub fn new(
        _parent_window: Option<&gtk4::gdk::Surface>,
        url: &str,
        _is_offscreen: bool,
        network_session: Option<&NetworkSession>,
        color_scheme: Option<&str>,
    ) -> Result<Self, String> {
        // WebKitGTK's default user-agent string is unusual enough that
        // many sites' bot/browser-detection treats it as unrecognized and
        // rejects the request outright — claude.ai returning a bare 403
        // "Request not allowed" being the case that prompted this fix.
        // Real Chrome/Firefox/Safari sail through the same detection
        // fine; WebKitGTK's own default string is what trips it, not
        // anything about the request itself. Presenting as a recent
        // desktop Chrome build (Linux) is the standard fix for embedded
        // WebKit views wanting full site compatibility — it's what
        // Electron, most other WebKitGTK browsers, and WebKitGTK's own
        // docs point to via set_user_agent_with_application_details, and
        // it's what makes claude.ai (and, per the same root cause,
        // figma.com/docs.google.com/etc.) load organically instead of
        // needing the compat.rs external-browser fallback at all.
        let settings = Settings::new();
        settings.set_user_agent(Some(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36",
        ));

        let web_view = match network_session {
            Some(ns) => WebView::builder()
                .network_session(ns)
                .settings(&settings)
                .build(),
            None => WebView::builder().settings(&settings).build(),
        };

        let url_str = url.to_string();
        let title_str = format!("Iron - {}", url_str);

        let widget = web_view.clone().upcast::<Widget>();
        widget.set_hexpand(true);
        widget.set_vexpand(true);
        widget.set_size_request(640, 480);

        let wrapper = Self {
            widget,
            web_view,
            url: Rc::new(RefCell::new(url_str.clone())),
            title: Rc::new(RefCell::new(title_str.clone())),
            is_loading: Rc::new(RefCell::new(true)),
        };

        // Apply colour scheme *before* loading the URL so the first
        // page render already sees the right scheme.
        if let Some(scheme) = color_scheme {
            wrapper.set_color_scheme(scheme);
        }

        wrapper.load_uri(&url_str);
        wrapper.widget.grab_focus();

        Ok(wrapper)
    }

    /// Returns the `NetworkSession` associated with this WebView.
    pub fn network_session(&self) -> Option<NetworkSession> {
        self.web_view.network_session()
    }

    pub fn load_uri(&self, url: &str) {
        *self.url.borrow_mut() = url.to_string();
        *self.title.borrow_mut() = format!("Iron - {}", url);
        self.web_view.load_uri(url);
    }

    pub fn reload(&self) {
        self.web_view.reload();
    }

    pub fn go_back(&self) {
        self.web_view.go_back();
    }

    pub fn go_forward(&self) {
        self.web_view.go_forward();
    }

    pub fn get_url(&self) -> String {
        self.url.borrow().clone()
    }

    pub fn get_title(&self) -> String {
        self.title.borrow().clone()
    }

    pub fn is_loading(&self) -> bool {
        *self.is_loading.borrow()
    }

    pub fn can_go_back(&self) -> bool {
        true
    }

    pub fn can_go_forward(&self) -> bool {
        true
    }

    pub fn set_color_scheme(&self, scheme: &str) {
        let scheme_str = match scheme {
            "dark" => "dark",
            _ => "light",
        };

        // CSS signal – inject :root { color-scheme } at User level so
        // prefers-color-scheme media queries evaluate to the chosen scheme.
        let signal_css = format!(":root {{ color-scheme: {}; }}\n", scheme_str);

        // 3. Gentle CSS fallback – injected at *Author* level (same cascade
        //    priority as the page’s own CSS).  This means responsive sites
        //    with more-specific selectors naturally override our fallback.
        //    Non-responsive sites that never set explicit body colours get
        //    a dark background + light text from these base rules.
        let (bg, fg) = if scheme_str == "dark" {
            ("#1a1a1a", "#e6e6e6")
        } else {
            ("#ffffff", "#1a1a1a")
        };
        let fallback_css = format!(
            "html {{ background-color: {}; }}\n\
            body {{ color: {}; }}\n",
            bg, fg
        );

        if let Some(ucm) = self.web_view.user_content_manager() {
            ucm.remove_all_style_sheets();

            // Signal sheet (highest priority, cannot be overridden).
            let signal_sheet = UserStyleSheet::new(
                &signal_css,
                UserContentInjectedFrames::AllFrames,
                UserStyleLevel::User,
                &[],
                &[],
            );
            ucm.add_style_sheet(&signal_sheet);

            // Fallback sheet (author priority, responsive sites override us).
            let fallback_sheet = UserStyleSheet::new(
                &fallback_css,
                UserContentInjectedFrames::AllFrames,
                UserStyleLevel::Author,
                &[],
                &[],
            );
            ucm.add_style_sheet(&fallback_sheet);
        }
    }

    pub fn execute_js(&self, script: &str) {
        let _ = self.web_view.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
    }

    pub fn find(&self, _text: &str, _forward: bool, _case_sensitive: bool) {
        eprintln!("[WebKit] Find not yet implemented");
    }

    pub fn stop_finding(&self) {
        eprintln!("[WebKit] Stop finding not yet implemented");
    }

    pub fn search_next(&self) {
        eprintln!("[WebKit] Search next not yet implemented");
    }

    pub fn grab_focus(&self) {
        self.widget.grab_focus();
    }

    /// Inject the AkSprayPaint-style recoloring JS via UserContentManager.
    /// The script runs at document end so it sees the full DOM.
    pub fn apply_recolor(&self, script: &str) {
        if let Some(ucm) = self.web_view.user_content_manager() {
            // Remove previous recolor scripts to avoid stacking
            ucm.remove_all_scripts();

            let user_script = UserScript::new(
                script,
                UserContentInjectedFrames::AllFrames,
                UserScriptInjectionTime::End,
                &[], // allow_list
                &[], // block_list
            );
            ucm.add_script(&user_script);
        }
    }

    /// Disable recoloring by removing all injected scripts and calling
    /// the JS deactivation hook.
    pub fn disable_recolor(&self) {
        if let Some(ucm) = self.web_view.user_content_manager() {
            ucm.remove_all_scripts();
        }
        self.execute_js("if(window.__iron_recolor_deactivate) window.__iron_recolor_deactivate();");
    }

    /// Registers a callback fired each time navigation commits to a new
    /// URI (WebKit's `load-changed` signal, `LoadEvent::Committed`).
    /// Passes the committed URL and the page's title *at that moment*
    /// (often empty/stale right after commit — `connect_title_changed`
    /// below is the reliable source for title updates).
    pub fn connect_navigation<F: Fn(String, Option<String>) + 'static>(&self, on_navigate: F) {
        self.web_view.connect_load_changed(move |wv, load_event| {
            if load_event == webkit6::LoadEvent::Committed {
                use webkit6::prelude::WebViewExt;
                let url = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let title = wv.title().map(|t| t.to_string());
                on_navigate(url, title);
            }
        });
    }

    /// Registers a callback fired whenever the page title changes
    /// (WebKit's `notify::title` signal on the WebView).
    pub fn connect_title_changed<F: Fn(String, String) + 'static>(&self, on_title_changed: F) {
        use webkit6::prelude::WebViewExt;
        self.web_view.connect_title_notify(move |wv| {
            let title = wv.title().map(|t| t.to_string()).unwrap_or_default();
            if title.is_empty() {
                return;
            }
            let url = wv.uri().map(|u| u.to_string()).unwrap_or_default();
            on_title_changed(url, title);
        });
    }

    /// Registers the JS→Rust bridge used by input_mode.rs to detect
    /// genuine (isTrusted) clicks into editable page elements, and
    /// re-injects the listener script after every navigation (it's
    /// deliberately NOT a persistent UserScript via the content
    /// manager's script list, since `disable_recolor()` above wipes
    /// that list wholesale with `remove_all_scripts()` and would take
    /// this out with it).
    ///
    /// NOTE: the exact WebKitGTK 6.0 / webkit6-rs signal shape for
    /// script-message-received (payload type, and whether the message
    /// name is a connect-time filter vs. a detailed-signal suffix)
    /// could not be verified against the real crate in this
    /// environment (no system WebKitGTK/GTK4 dev libraries available
    /// to build against). Verify this compiles and fires correctly
    /// against your actual webkit6 crate version before relying on
    /// it — the capture-phase key handling in main.rs works
    /// independently of this and is the part to trust first.
    pub fn setup_input_mode_bridge<F: Fn(&str) + 'static>(&self, on_message: F) {
        if let Some(ucm) = self.web_view.user_content_manager() {
            ucm.register_script_message_handler("iron_input_mode", None);

            use glib::object::ObjectExt;
            ucm.connect_local(
                "script-message-received::iron_input_mode",
                false,
                move |values| {
                    if let Some(payload) = values.get(1) {
                        if let Ok(jsc) = payload.get::<webkit6::javascriptcore::Value>() {
                            let s = jsc.to_str();
                            on_message(s.as_str());
                        }
                    }
                    None
                },
            );
        }

        let web_view = self.web_view.clone();
        self.web_view.connect_load_changed(move |_, load_event| {
            if load_event == webkit6::LoadEvent::Finished {
                let _ = web_view.evaluate_javascript(
                    crate::input_mode::InputMode::BRIDGE_SCRIPT,
                    None,
                    None,
                    None::<&gio::Cancellable>,
                    |_| {},
                );
            }
        });
    }

    /// Registers a callback fired with (estimated_progress 0.0-1.0,
    /// is_loading) whenever either changes, for driving a top-of-page
    /// loading bar. Uses WebKitWebView's standard GObject property
    /// notify signals (estimated-load-progress / is-loading), which
    /// is a well-established, consistently-generated binding pattern
    /// across webkit6-rs — higher confidence than the custom
    /// script-message-received signal used above.
    pub fn connect_progress<F: Fn(f64, bool) + 'static>(&self, on_progress: F) {
        use webkit6::prelude::WebViewExt;
        let on_progress = Rc::new(on_progress);

        let cb1 = on_progress.clone();
        self.web_view.connect_estimated_load_progress_notify(move |wv| {
            cb1(wv.estimated_load_progress(), wv.is_loading());
        });

        self.web_view.connect_is_loading_notify(move |wv| {
            on_progress(wv.estimated_load_progress(), wv.is_loading());
        });
    }

    /// Handles WebKit's `run-file-chooser` signal, which fires when a
    /// page's `<input type="file">` is activated. Shows GTK4's native
    /// file picker (single- or multi-select, matching what the page
    /// asked for) and reports the chosen path(s) back to WebKit, or
    /// cancels the upload if the user closes the dialog without
    /// picking anything.
    ///
    /// NOTE: could not compile-verify this against the real webkit6
    /// crate in this sandbox (no system WebKitGTK/GTK4 dev libraries
    /// available to build against) — same limitation as
    /// setup_input_mode_bridge above. The signal name
    /// (run-file-chooser) and FileChooserRequest's method names
    /// (select_files/cancel) are carried over from the underlying
    /// WebKitGTK C API with reasonable confidence, but the exact
    /// method-name casing/signature in this specific webkit6-rs
    /// version needs a real build to confirm.
    /// Handles WebKit's `run-file-chooser` signal, which fires when a
    /// page's `<input type="file">` is activated. Shows GTK4's native
    /// file picker (single- or multi-select, matching what the page
    /// asked for) and reports the chosen path(s) back to WebKit, or
    /// cancels the upload if the user closes the dialog without
    /// picking anything.
    ///
    /// Uses the classic gtk4::FileChooserDialog rather than the newer
    /// gtk4::FileDialog (GTK 4.10+) — the latter doesn't exist in
    /// this project's gtk4 crate version.
    ///
    /// NOTE: could not compile-verify this against the real webkit6
    /// crate in this sandbox (no system WebKitGTK/GTK4 dev libraries
    /// available to build against) — same limitation as
    /// setup_input_mode_bridge above. The signal name
    /// (run-file-chooser) and FileChooserRequest's method names
    /// (select_multiple/select_files/cancel) are carried over from
    /// the underlying WebKitGTK C API with reasonable confidence, but
    /// exact casing/signature in this webkit6-rs version needs a
    /// real build to confirm.
    pub fn setup_file_chooser(&self, parent_window: gtk4::Window) {
        use webkit6::prelude::WebViewExt;
        self.web_view.connect_run_file_chooser(move |_wv, request| {
            let multiple = request.selects_multiple();
            let request_owned = request.clone();

            if multiple {
                let dialog = gtk4::FileChooserDialog::new(
                    Some("Select Files"),
                    Some(&parent_window),
                    gtk4::FileChooserAction::Open,
                    &[
                        ("Cancel", gtk4::ResponseType::Cancel),
                        ("Open", gtk4::ResponseType::Accept),
                    ],
                );
                dialog.set_select_multiple(true);
                dialog.connect_response(move |dialog, response| {
                    if response == gtk4::ResponseType::Accept {
                        let paths: Vec<String> = dialog
                            .files()
                            .iter::<gio::File>()
                            .filter_map(|f| f.ok())
                            .filter_map(|f| f.path())
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        if paths.is_empty() {
                            request_owned.cancel();
                        } else {
                            let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
                            request_owned.select_files(&refs);
                        }
                    } else {
                        request_owned.cancel();
                    }
                    dialog.close();
                });
                dialog.show();
            } else {
                let dialog = gtk4::FileChooserDialog::new(
                    Some("Select File"),
                    Some(&parent_window),
                    gtk4::FileChooserAction::Open,
                    &[
                        ("Cancel", gtk4::ResponseType::Cancel),
                        ("Open", gtk4::ResponseType::Accept),
                    ],
                );
                dialog.connect_response(move |dialog, response| {
                    if response == gtk4::ResponseType::Accept {
                        if let Some(path) = dialog.file().and_then(|f| f.path()) {
                            let path_str = path.to_string_lossy().to_string();
                            request_owned.select_files(&[path_str.as_str()]);
                        } else {
                            request_owned.cancel();
                        }
                    } else {
                        request_owned.cancel();
                    }
                    dialog.close();
                });
                dialog.show();
            }

            true
        });
    }

    /// Registers a navigation guard consulted for every main-frame
    /// navigation policy decision (link clicks, form submissions, JS
    /// navigations, redirects, and `load_uri` calls). The guard
    /// returns true when it has taken over the URL (e.g. handed it to
    /// an external Chromium — see chromium.rs); the navigation is
    /// then cancelled in WebKit and Iron stays on the current page.
    /// Returning false lets the navigation proceed normally.
    ///
    /// This is what makes the Chromium domain list work for
    /// navigations that happen *inside* an existing window — engine
    /// selection in `Browser::open` only ever ran at window creation.
    pub fn setup_navigation_guard<F: Fn(&str) -> bool + 'static>(&self, guard: F) {
        use webkit6::prelude::{PolicyDecisionExt, WebViewExt};
        self.web_view.connect_decide_policy(move |_wv, decision, decision_type| {
            if decision_type != webkit6::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(nav_decision) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() else {
                return false;
            };
            let Some(action) = nav_decision.navigation_action() else {
                return false;
            };
            let Some(request) = action.request() else {
                return false;
            };
            let Some(uri) = request.uri() else {
                return false;
            };
            if guard(uri.as_str()) {
                decision.ignore();
                return true;
            }
            false
        });
    }

    /// Registers the JS→Rust bridge used by hints.rs to learn when
    /// the page-side hint code finished on its own (it auto-clicks
    /// and deactivates when filtering narrows to a single hint).
    /// Without this, Rust kept believing hint mode was active after
    /// the hints were already gone and swallowed the user's typing.
    /// Mirrors the `setup_input_mode_bridge` pattern above.
    pub fn setup_hint_bridge<F: Fn() + 'static>(&self, on_done: F) {
        if let Some(ucm) = self.web_view.user_content_manager() {
            ucm.register_script_message_handler("iron_hints", None);

            use glib::object::ObjectExt;
            ucm.connect_local(
                "script-message-received::iron_hints",
                false,
                move |_values| {
                    on_done();
                    None
                },
            );
        }
    }

    /// Handles WebKit's `create` signal, which fires when a page
    /// tries to open a new window/tab (`target="_blank"`, JS
    /// `window.open()`, etc). Iron's model is one window per page,
    /// so the target URI is handed to `on_new_window` — main.rs
    /// opens a real Iron window for it — and no WebKit-level view
    /// is returned.
    ///
    /// This used to return a "related" WebView that was never
    /// attached to any GTK container and never shown, on the theory
    /// that it only needed to exist so downloads routed through a
    /// new-tab link would still fire the session's download-started
    /// handler. In practice the overwhelming majority of
    /// target=_blank links are ordinary pages: they loaded fully —
    /// scripts, timers and all — inside a view the user could not
    /// see, so the click appeared to do nothing at all (the "links
    /// not opening" report), and every such click left another
    /// live, invisible page rendering for the rest of the session,
    /// which is also why long sessions got progressively slower.
    /// Downloads still work through the new window: a navigation
    /// that turns into a download fires the shared
    /// NetworkSession's download-started handler (see download.rs)
    /// exactly as a same-window download does.
    pub fn setup_new_window_handler<F: Fn(String) + 'static>(&self, on_new_window: F) {
        use webkit6::prelude::WebViewExt;
        self.web_view.connect_create(move |_web_view, navigation_action| {
            if let Some(request) = navigation_action.request() {
                if let Some(uri) = request.uri() {
                    on_new_window(uri.to_string());
                }
            }
            None
        });
    }

    /// Registers recovery for failed page loads.
    ///
    /// When WebKit's network process dies — observed in the wild as
    /// a libsoup HTTP/2 assertion abort (SIGABRT in
    /// WebKitNetworkProcess) that takes ALL networking down with it
    /// — WebKit respawns the process, but every in-flight load fails
    /// and, with no handler registered, the user was left staring at
    /// a dead page with no indication anything had gone wrong. This
    /// handler logs every load failure to stderr, and for
    /// transport-level failures (anything in WebKit's network-error
    /// domain except an explicit user cancellation, or a GIO
    /// transport error) it retries the load exactly once: by the
    /// time the failure surfaces, the replacement network process
    /// is up, so the retry normally succeeds. The once-per-URI
    /// guard (15s window, cleared on the next committed navigation)
    /// makes a retry loop impossible — a genuinely unreachable page
    /// fails twice and then stays failed, as it should.
    pub fn setup_load_failure_recovery(&self) {
        // (uri, when) of the most recent automatic retry, if any.
        let last_retry: Rc<RefCell<Option<(String, std::time::Instant)>>> =
            Rc::new(RefCell::new(None));

        {
            let last_retry = last_retry.clone();
            self.web_view.connect_load_changed(move |_wv, load_event| {
                if load_event == webkit6::LoadEvent::Committed {
                    *last_retry.borrow_mut() = None;
                }
            });
        }

        self.web_view.connect_load_failed(move |wv, _load_event, failing_uri, error| {
            eprintln!("[load] failed for {}: {}", failing_uri, error);
            if !load_error_is_recoverable(error) {
                return false;
            }
            let now = std::time::Instant::now();
            let mut guard = last_retry.borrow_mut();
            if let Some((uri, when)) = guard.as_ref() {
                if uri == failing_uri
                    && now.duration_since(*when) < std::time::Duration::from_secs(15)
                {
                    return false;
                }
            }
            *guard = Some((failing_uri.to_string(), now));
            drop(guard);
            wv.load_uri(failing_uri);
            true
        });
    }
}

/// Classifies a `load-failed` error as a transport-level failure
/// worth one automatic retry (see `setup_load_failure_recovery`).
/// Kept as a free function over the error value alone so it can be
/// unit-tested with synthetic GErrors, without a live WebView.
fn load_error_is_recoverable(error: &glib::Error) -> bool {
    // WebKit's own network errors: everything except an explicit
    // cancellation (user pressed stop, or a newer load superseded
    // this one — retrying either would resurrect a page the user
    // deliberately left).
    if let Some(kind) = error.kind::<webkit6::NetworkError>() {
        return kind != webkit6::NetworkError::Cancelled;
    }
    // GIO transport errors — including the IPC channel to the
    // network process dying underneath an in-flight load, which is
    // exactly what a WebKitNetworkProcess crash surfaces as.
    error.kind::<gio::IOErrorEnum>().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_failure_is_recoverable() {
        let err = glib::Error::new(webkit6::NetworkError::Failed, "boom");
        assert!(load_error_is_recoverable(&err));
    }

    #[test]
    fn network_transport_error_is_recoverable() {
        // WEBKIT_NETWORK_ERROR_TRANSPORT is the class a dead
        // network process surfaces as.
        let err = glib::Error::new(webkit6::NetworkError::Transport, "died");
        assert!(load_error_is_recoverable(&err));
    }

    #[test]
    fn user_cancellation_is_not_recoverable() {
        let err = glib::Error::new(webkit6::NetworkError::Cancelled, "stopped");
        assert!(!load_error_is_recoverable(&err));
    }

    #[test]
    fn gio_transport_error_is_recoverable() {
        let err = glib::Error::new(gio::IOErrorEnum::Failed, "channel died");
        assert!(load_error_is_recoverable(&err));
    }

    #[test]
    fn unrelated_error_is_not_recoverable() {
        let err = glib::Error::new(glib::FileError::Noent, "no such file");
        assert!(!load_error_is_recoverable(&err));
    }
}