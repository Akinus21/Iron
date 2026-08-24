//! CEF-backed browser wrapper, gated behind the `cef` cargo feature.
//!
//! GTK4 removed `GtkSocket`/XEmbed, so there is no first-class "give me
//! a socket widget and hand its XID to a foreign process" primitive
//! like there was in GTK3. Instead we do what CEF's own Linux GTK
//! examples do by hand: realize a plain widget, pull its X11 window ID
//! via `gdk4_x11`, and pass that XID to CEF as `WindowInfo::parent_window`
//! for a normal *windowed* (not off-screen) browser. CEF then creates
//! its own X11 child window under that XID. We resize that child window
//! ourselves on GTK size-allocate, since CEF's Linux windowed mode
//! doesn't auto-track a foreign parent's size the way it does on
//! Windows/macOS.
//!
//! Status: this is the first working slice of the hybrid engine — proof
//! that CEF can be embedded inside Iron's actual window via Xwayland,
//! not a feature-complete replacement for WebKitBrowserWrapper. Hints,
//! find-in-page, the download manager hookup, and the input-mode bridge
//! all still only exist for WebKit; see the TODOs below. Wire those up
//! incrementally once basic embedding is confirmed working on real
//! hardware (this module can't be exercised in a headless sandbox with
//! no CEF binaries and no X/Wayland display — see docs/cef-engine.md).

use gtk4::prelude::*;
use gtk4::{DrawingArea, Widget};
use std::cell::RefCell;
use std::rc::Rc;

use cef::rc::{Rc as CefRc, RcImpl};
use cef::{
    args::Args, browser_host_create_browser, sys, App, Browser, BrowserSettings, BrowserView,
    Client, ImplApp, ImplBrowser, ImplBrowserHost, ImplBrowserView, ImplClient, ImplFrame,
    ImplLifeSpanHandler, LifeSpanHandler, LogSeverity, MainArgs, RenderHandler, Settings,
    WindowInfo, WrapApp, WrapClient, WrapLifeSpanHandler,
};

thread_local! {
    static CEF_INITIALIZED: RefCell<bool> = RefCell::new(false);
}

/// Must be called at the very top of `main()`, before GTK's application
/// is built, and BEFORE any argv is otherwise consumed. CEF spawns
/// itself as a subprocess (renderer, GPU, zygote, etc) re-executing the
/// same binary with extra flags; `execute_process` detects that case
/// and returns a non-negative exit code, which must terminate the
/// process immediately without touching GTK/WebKit at all. Returns
/// `Some(code)` when this invocation WAS a CEF subprocess (caller
/// should `std::process::exit(code)`), or `None` for the normal
/// browser-process path, which continues into GTK's own `app.run()`.
///
/// NOTE: the exact function names below (`Args::new`, `MainArgs::new`,
/// `execute_process`) match cef-rs's `cefsimple` example as of the
/// tauri-apps/cef-rs README at time of writing. Diff against
/// `examples/cefsimple/src/main.rs` in the `cef` crate version actually
/// pinned in Cargo.toml before relying on this — cef-rs's high-level
/// API has shifted across versions.
pub fn cef_pre_gtk_init() -> Option<i32> {
    let args = Args::new();

    let mut app = SimpleApp::new();

    let ret = cef::execute_process(
        Some(args.as_main_args()),
        Some(&mut app.clone()),
        std::ptr::null_mut(),
    );
    if ret >= 0 {
        return Some(ret);
    }

    let mut settings = Settings::default();
    // Windowed (not off-screen) embedding into our own GTK widget.
    settings.windowless_rendering_enabled = 0;
    // Linux/Windows only (not macOS) — lets CEF run its own UI thread
    // instead of requiring us to pump `do_message_loop_work()` inside
    // GTK's main loop every tick.
    settings.multi_threaded_message_loop = 1;
    settings.log_severity = LogSeverity::WARNING;

    cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );

    CEF_INITIALIZED.with(|c| *c.borrow_mut() = true);
    None
}

/// Call once at process exit (after `app.run()` returns in main.rs),
/// mirroring `cef_pre_gtk_init`.
pub fn cef_shutdown() {
    if CEF_INITIALIZED.with(|c| *c.borrow()) {
        cef::shutdown();
    }
}

// --- Minimal App/Client, no browser-process handler customization yet ---
// TODO: add real trait methods (get_browser_process_handler, life-span
// hooks, etc.) once needed. wrap_app!/wrap_client! aren't
// #[macro_export]-ed by this cef-rs version (confirmed by reading the
// crate's own bindings source — calling them as `cef::wrap_app!` is a
// dead end regardless of syntax), so this is that macro's expansion
// written out by hand: the boilerplate every ImplApp/ImplClient
// implementor needs (the cef_object refcount pointer, Clone, Rc,
// WrapApp/WrapClient). See cef-151's src/bindings/*.rs, macro_rules
// wrap_app / wrap_client, for the pattern this mirrors.
pub struct SimpleApp {
    cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_app_t, Self>,
}
impl SimpleApp {
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> App {
        App::new(Self { cef_object: std::ptr::null_mut() })
    }
}
impl WrapApp for SimpleApp {
    fn wrap_rc(&mut self, cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_app_t, Self>) {
        self.cef_object = cef_object;
    }
}
impl Clone for SimpleApp {
    fn clone(&self) -> Self {
        unsafe {
            let rc_impl = &mut *self.cef_object;
            rc_impl.interface.add_ref();
        }
        Self { cef_object: self.cef_object }
    }
}
impl CefRc for SimpleApp {
    fn as_base(&self) -> &cef::sys::cef_base_ref_counted_t {
        unsafe {
            let base = &*self.cef_object;
            std::mem::transmute(&base.cef_object)
        }
    }
}
impl ImplApp for SimpleApp {
    fn get_raw(&self) -> *mut cef::sys::_cef_app_t {
        self.cef_object.cast()
    }
}

pub struct SimpleClient {
    cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_client_t, Self>,
    // Shared with the life-span handler below: CEF hands us the actual
    // `Browser` asynchronously via `on_after_created`, not as
    // `browser_host_create_browser`'s return value (that's just a
    // c_int indicating the *request* was accepted) — this is the slot
    // that call gets stored into once CEF actually creates it.
    slot: Rc<RefCell<Option<Browser>>>,
}
impl SimpleClient {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(slot: Rc<RefCell<Option<Browser>>>) -> Client {
        Client::new(Self { cef_object: std::ptr::null_mut(), slot })
    }
}
impl WrapClient for SimpleClient {
    fn wrap_rc(&mut self, cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_client_t, Self>) {
        self.cef_object = cef_object;
    }
}
impl Clone for SimpleClient {
    fn clone(&self) -> Self {
        unsafe {
            let rc_impl = &mut *self.cef_object;
            rc_impl.interface.add_ref();
        }
        Self { cef_object: self.cef_object, slot: self.slot.clone() }
    }
}
impl CefRc for SimpleClient {
    fn as_base(&self) -> &cef::sys::cef_base_ref_counted_t {
        unsafe {
            let base = &*self.cef_object;
            std::mem::transmute(&base.cef_object)
        }
    }
}
impl ImplClient for SimpleClient {
    fn get_raw(&self) -> *mut cef::sys::_cef_client_t {
        self.cef_object.cast()
    }
    fn life_span_handler(&self) -> Option<LifeSpanHandler> {
        Some(SimpleLifeSpanHandler::new(self.slot.clone()))
    }
}

pub struct SimpleLifeSpanHandler {
    cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_life_span_handler_t, Self>,
    slot: Rc<RefCell<Option<Browser>>>,
}
impl SimpleLifeSpanHandler {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(slot: Rc<RefCell<Option<Browser>>>) -> LifeSpanHandler {
        LifeSpanHandler::new(Self { cef_object: std::ptr::null_mut(), slot })
    }
}
impl WrapLifeSpanHandler for SimpleLifeSpanHandler {
    fn wrap_rc(&mut self, cef_object: *mut cef::rc::RcImpl<cef::sys::_cef_life_span_handler_t, Self>) {
        self.cef_object = cef_object;
    }
}
impl Clone for SimpleLifeSpanHandler {
    fn clone(&self) -> Self {
        unsafe {
            let rc_impl = &mut *self.cef_object;
            rc_impl.interface.add_ref();
        }
        Self { cef_object: self.cef_object, slot: self.slot.clone() }
    }
}
impl CefRc for SimpleLifeSpanHandler {
    fn as_base(&self) -> &cef::sys::cef_base_ref_counted_t {
        unsafe {
            let base = &*self.cef_object;
            std::mem::transmute(&base.cef_object)
        }
    }
}
impl ImplLifeSpanHandler for SimpleLifeSpanHandler {
    fn get_raw(&self) -> *mut cef::sys::_cef_life_span_handler_t {
        self.cef_object.cast()
    }
    fn on_after_created(&self, browser: Option<&mut Browser>) {
        *self.slot.borrow_mut() = browser.map(|b| b.clone());
    }
}

#[derive(Clone)]
pub struct CefBrowserWrapper {
    pub widget: Widget,
    area: DrawingArea,
    browser: Rc<RefCell<Option<Browser>>>,
    url: Rc<RefCell<String>>,
    title: Rc<RefCell<String>>,
}

impl CefBrowserWrapper {
    pub fn new(url: &str) -> Result<Self, String> {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_size_request(640, 480);
        let widget: Widget = area.clone().upcast();

        let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
        let wrapper = Self {
            widget,
            area: area.clone(),
            browser: browser_slot.clone(),
            url: Rc::new(RefCell::new(url.to_string())),
            title: Rc::new(RefCell::new(String::new())),
        };

        // Can't create the CEF browser until the widget is realized —
        // only then does it have a native X11 surface we can pull an
        // XID from. `connect_realize` fires once, the first time the
        // widget gets a GdkSurface.
        let url_owned = url.to_string();
        let browser_slot_realize = browser_slot.clone();
        area.connect_realize(move |w| {
            create_cef_browser_for_widget(w, &url_owned, browser_slot_realize.clone());
        });

        // CEF's windowed X11 child doesn't track its GTK parent's size
        // automatically the way it would under Win32/Cocoa — resize it
        // by hand on every size-allocate.
        let browser_slot_resize = browser_slot.clone();
        area.connect_resize(move |_w, width, height| {
            if let Some(browser) = browser_slot_resize.borrow().as_ref() {
                if let Some(host) = browser.host() {
                    resize_cef_child_window(&host, width, height);
                }
            }
        });

        Ok(wrapper)
    }

    pub fn load_uri(&self, url: &str) {
        *self.url.borrow_mut() = url.to_string();
        if let Some(browser) = self.browser.borrow().as_ref() {
            if let Some(frame) = browser.main_frame() {
                frame.load_url(Some(&url.into()));
            }
        }
        // If the browser isn't created yet (widget not realized), the
        // URL is picked up from `self.url` when `create_cef_browser_for_widget`
        // runs on realize.
    }

    pub fn reload(&self) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            browser.reload();
        }
    }

    pub fn go_back(&self) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            browser.go_back();
        }
    }

    pub fn go_forward(&self) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            browser.go_forward();
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.browser.borrow().as_ref().map(|b| b.can_go_back() != 0).unwrap_or(false)
    }

    pub fn can_go_forward(&self) -> bool {
        self.browser.borrow().as_ref().map(|b| b.can_go_forward() != 0).unwrap_or(false)
    }

    pub fn get_url(&self) -> String {
        self.url.borrow().clone()
    }

    pub fn get_title(&self) -> String {
        self.title.borrow().clone()
    }

    pub fn is_loading(&self) -> bool {
        self.browser.borrow().as_ref().map(|b| b.is_loading() != 0).unwrap_or(true)
    }

    // TODO: real dark/light injection like WebKitBrowserWrapper's
    // set_color_scheme — CEF has `SetPreference`/DevTools protocol
    // theming hooks; not wired yet, this is a no-op placeholder so the
    // unified `Browser` enum in engine.rs compiles cleanly.
    pub fn set_color_scheme(&self, _scheme: &str) {}

    pub fn execute_js(&self, script: &str) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            if let Some(frame) = browser.main_frame() {
                frame.execute_java_script(Some(&script.into()), None, 0);
            }
        }
    }

    // CEF's find is a native host API — `Find(search_text, forward,
    // match_case, find_next)` on the browser host. This is closer to a
    // real implementation than WebKit's current stub (see
    // webkit_browser.rs's `find`/`stop_finding` — still unimplemented
    // there), but signatures are kept matching so `Browser::find` can
    // delegate uniformly. `find_next` is inferred here as "this isn't
    // the first call for the current search text" — plumbing that
    // properly through from find.rs (which currently doesn't track it)
    // is a follow-up.
    pub fn find(&self, text: &str, forward: bool, case_sensitive: bool) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            if let Some(host) = browser.host() {
                host.find(Some(&text.into()), forward as i32, case_sensitive as i32, 0);
            }
        }
    }

    pub fn stop_finding(&self) {
        if let Some(browser) = self.browser.borrow().as_ref() {
            if let Some(host) = browser.host() {
                host.stop_finding(1);
            }
        }
    }

    pub fn search_next(&self) {
        // No current-search-text tracking yet on either engine's side —
        // find.rs itself doesn't retain the active query outside its
        // own entry widget. Real "next match" needs that plumbed
        // through first; leaving as a stub like WebKit's for now rather
        // than guessing at search text to pass here.
        eprintln!("[CEF] Search next not yet wired — needs current query tracked in find.rs first");
    }
}

fn create_cef_browser_for_widget(widget: &DrawingArea, url: &str, slot: Rc<RefCell<Option<Browser>>>) {
    let Some(surface) = widget.native().and_then(|n| n.surface()) else {
        eprintln!("[cef] widget realized but no native surface — cannot embed");
        return;
    };

    // Requires Xwayland to be present when running under a Wayland
    // compositor (Niri) — already confirmed present on the Niello
    // image. Under a native X11 session this is a no-op cast.
    let xid: u64 = match gdk4_x11::X11Surface::xid(
        &surface.downcast::<gdk4_x11::X11Surface>().expect(
            "GDK surface is not an X11Surface — is GDK_BACKEND=x11 set, or is Xwayland actually running?",
        ),
    ) {
        xid => xid,
    };

    let alloc_w = widget.allocated_width().max(1);
    let alloc_h = widget.allocated_height().max(1);

    let mut window_info = WindowInfo::default();
    window_info.parent_window = sys::cef_window_handle_t::from(xid);
    window_info.windowless_rendering_enabled = 0;
    window_info.bounds = sys::cef_rect_t {
        x: 0,
        y: 0,
        width: alloc_w,
        height: alloc_h,
    }
    .into();

    let mut client = SimpleClient::new(slot);
    let browser_settings = BrowserSettings::default();

    // Fire-and-forget: this only requests browser creation. CEF
    // delivers the actual `Browser` asynchronously via
    // `SimpleLifeSpanHandler::on_after_created` above, which is why
    // `slot` was handed to the client rather than being filled in
    // here directly.
    let ok = browser_host_create_browser(
        Some(&window_info),
        Some(&mut client),
        Some(&url.into()),
        Some(&browser_settings),
        Option::<&mut cef::DictionaryValue>::None,
        Option::<&mut cef::RequestContext>::None,
    );

    if ok == 0 {
        eprintln!("[cef] browser_host_create_browser failed synchronously (returned 0) — check CEF_PATH / LD_LIBRARY_PATH and that this binary was launched via the CEF-execute-process gate in main()");
    }
}

fn resize_cef_child_window(host: &impl ImplBrowserHost, width: i32, height: i32) {
    // CEF's own Linux/GTK samples do this with a direct XResizeWindow
    // call on the CEF child's own XID (obtained from
    // `host.get_window_handle()`), since there's no higher-level
    // "SetBounds" that repositions a *windowed* (non-OSR) Linux
    // browser's underlying X window. Left as a follow-up: wire the
    // `x11` crate (already a Cargo.toml dependency) here the same way
    // `cef/tests/cefsimple/cefsimple_linux.cc`'s GTK size-allocate
    // handler does, once `host.get_window_handle()`'s exact return type
    // in this cef-rs version is confirmed against docs.rs.
    let _ = (host, width, height);
}
