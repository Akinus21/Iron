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
use std::ffi::c_void;
use std::rc::Rc;

#[cfg(feature = "cef")]
use gdk4_x11::X11Surface;
#[cfg(feature = "cef")]
use x11::xlib;

use cef::{
    args::Args, browser_host_create_browser, command_line_get_global, sys, App, Browser,
    BrowserSettings, CefString, Client, ImplApp, ImplBrowser, ImplBrowserHost, ImplClient,
    ImplCommandLine, ImplFrame, ImplLifeSpanHandler, LifeSpanHandler, LogSeverity, Settings,
    WindowInfo, WrapApp, WrapClient, WrapLifeSpanHandler,
};

// The CEF `wrap_app!` / `wrap_client!` / `wrap_life_span_handler!`
// macros emit, for each generated wrapper struct, an
// `impl Clone for $name { ... rc_impl.interface.add_ref() ... }`
// whose body calls the trait method `Rc::add_ref` (defined in cef
// 151.8.0+151.3.24's `src/rc.rs:18` with a default body that calls
// `self.as_base().add_ref()`). The struct types implement the trait
// via the macro, but the *trait* must be in scope at the call site
// for the method to resolve. Bringing it in via `as _` imports the
// trait anonymously — its methods become callable on the types that
// implement it, but no name is bound in either the type or value
// namespace, so it does not collide with `std::rc::Rc` (which is
// still used directly as the field type for
// `slot: Rc<RefCell<Option<Browser>>>` and as the function-signature
// type in `create_cef_browser_for_widget`).
use cef::rc::Rc as _;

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

    // Version sanity check, BEFORE anything else touches libcef. The
    // `api_hash` call asks the C side to confirm the running
    // libcef.so matches the version of the `cef` crate we were
    // compiled against. A mismatch (caused by a stale installed
    // bottle vs. the binary's bundled CEF runtime, or a fresh
    // `cargo build` re-resolving `cef = "151"` to a different patch
    // than the bundled CEF) used to surface much later as the
    // confusing `CefApp_0_CToCpp called with invalid version -1`
    // crash inside CEF's CToCpp ctor when `cef::initialize` wraps
    // our App pointer — panicking here instead, with the version
    // numbers in the message, makes the actual cause visible.
    //
    // `CEF_API_VERSION_LAST` is the highest API version this `cef`
    // crate (151.8.0+151.3.24) knows about. The C-side check fails
    // if the loaded libcef.so was built against a newer API than
    // the Rust bindings were generated for — exactly the failure
    // mode a `cef-dll-sys`/`cef` patch-version drift produces.
    //
    // Safe to call before `execute_process` — it's a pure C-side
    // ABI check, no subprocess or message-loop involvement.
    let _ = cef::api_hash(sys::CEF_API_VERSION_LAST, 0);

    // Step 1: execute_process MUST run first. Pass None for the App here
    // (matches cef-rs's cefsimple reference: subprocess path doesn't need
    // an App, and constructing/passing one before this call is what
    // triggered the CefApp_0_CToCpp "invalid version -1" crash before
    // the fix — the App::new() that happens later in this function
    // is what actually populates the C-side cef_app_t via wrap_rc,
    // which is the order cef-rs's cefsimple example uses).
    let ret = cef::execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    if ret >= 0 {
        return Some(ret);
    }

    // Step 2: Now (and only on the browser-process path) construct the App.
    let mut app = SimpleApp::new();

    // Step 3: Settings + initialize, passing the App.
    //
    // `no_sandbox = 1` is REQUIRED for Homebrew-bottle deployments:
    // Chromium's zygote tries to launch in a SUID sandbox by default,
    // and Homebrew formulas don't install setuid binaries (the
    // `chrome-sandbox` SUID helper isn't shipped in the bottle).
    // Without this, the zygote process hits `assert` at
    // `zygote_host_impl_linux.cc:221` and the browser traps. The
    // upstream `cefsimple` example follows the same pattern with
    // `no_sandbox: !cfg!(feature = "sandbox") as _` — sandbox is off
    // unless the consumer explicitly enables it.
    //
    // `disable_signal_handlers = 1` lets GTK's GLib main loop own
    // SIGINT/SIGTERM. Without it, CEF installs its own handlers that
    // race GTK's, and Ctrl+C in a terminal kills the process group
    // messily rather than the GTK way.
    let mut settings = Settings::default();
    settings.windowless_rendering_enabled = 0;
    settings.multi_threaded_message_loop = 1;
    settings.log_severity = LogSeverity::WARNING;
    settings.no_sandbox = 1;
    settings.disable_signal_handlers = 1;

    // Tell Chromium not to spawn a GPU subprocess. The GPU process
    // launches as its own CEF subprocess and tries to initialize
    // OpenGL via the X server; on Wayland+Xwayland setups (and
    // generally any GTK windowed embed) it consistently fails with
    // `GPU process launch failed: error_code=1002` followed by the
    // FATAL `GPU process isn't usable. Goodbye.` from
    // `gpu_data_manager_impl_private.cc:417` that traps the process.
    //
    // This is the upstream `cef-rs` recommendation for windowed GTK
    // embeds (see the cef-rs README and examples/cefsimple), and
    // matches what every CEF-on-Linux-GTK integration does — there's
    // no X11/EGL/GLX stack initialization that's reliably portable
    // across Wayland compositors. Skipping the GPU process leaves
    // Chromium in software-rendering mode, which is what the user
    // actually wants here anyway (Iron's GTK4 chrome is the visible
    // window; the CEF browser view renders into an X11 child window
    // that we resize by hand).
    //
    // The CommandLine is created during `cef::execute_process` above
    // (it consumes the `--type=` flag CEF uses to identify its own
    // subprocesses), so appending switches here — after execute_process,
    // before initialize — is the canonical placement.
    let cmd_line = command_line_get_global()
        .expect("command_line_get_global must succeed after execute_process");
    cmd_line.append_switch(Some(&CefString::from("disable-gpu")));
    cmd_line.append_switch(Some(&CefString::from("disable-gpu-compositing")));
    cmd_line.append_switch(Some(&CefString::from("disable-software-rasterizer")));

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

// The App / Client / LifeSpanHandler below are generated via cef-rs's
// `wrap_app!`, `wrap_client!`, and `wrap_life_span_handler!` macros
// (`#[macro_export]`ed from the per-arch bindings module, so they ARE
// reachable as `cef::wrap_app! { ... }` etc.). This is the canonical,
// supported pattern shown in upstream `examples/cefsimple`. The earlier
// hand-rolled boilerplate that lived here shipped `cef_object` as a NULL
// raw pointer, which CEF's CToCpp constructor dereferenced and aborted
// with `CefApp_0_CToCpp called with invalid version -1` — the macro
// path is what avoids that crash.
//
// App has no state of its own (Iron doesn't use browser_process_handler
// callbacks), so the fielded-empty-struct arm of the macro is enough.
// The legacy `struct Name;` arm (used in earlier commits) self-recurses
// into arm 2 internally — in `cef 151.8.0+151.3.24`, that recursive
// `wrap_app!` lookup fails because the macro is re-exported via
// `pub use bindings::*;` and Rust's macro hygiene treats the
// self-recursion as out-of-scope, raising E0433 ("cannot find macro
// `wrap_app` in this scope") even at the *outer* `cef::wrap_app!`
// call site. Routing through arm 2 directly with empty fields skips
// the recursion entirely and produces the same `pub fn new(...) ->
// App` + `impl WrapApp` + `impl ImplApp` + `impl Clone` + `impl Rc`
// + inner `cef_object` field set. The empty `impl App {}` is still
// required: arm 2 requires an `impl App { ... }` block to be present
// even when empty (macro aborts without it with "missing tokens ...
// while trying to match keyword `impl`"). Note this also changes
// `WrapApp` reachability — the macro emits unqualified `impl WrapApp
// for $name`, so `WrapApp` (and `ImplApp`) must already be `use`'d
// at the call site, which they are above.
cef::wrap_app! {
    pub struct SimpleApp {}

    impl App {}
}

// Client carries the shared slot the LifeSpanHandler fills in once CEF
// hands us the actual `Browser` asynchronously via on_after_created
// (browser_host_create_browser's return value is just a c_int — the
// Browser comes back through the callback, not the call site).
cef::wrap_client! {
    struct SimpleClient {
        slot: Rc<RefCell<Option<Browser>>>,
    }
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(SimpleLifeSpanHandler::new(self.slot.clone()))
        }
    }
}

// LifeSpanHandler shares the same slot — the Client hands its Rc clone
// in above, and the handler writes into it on on_after_created.
cef::wrap_life_span_handler! {
    struct SimpleLifeSpanHandler {
        slot: Rc<RefCell<Option<Browser>>>,
    }
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            *self.slot.borrow_mut() = browser.map(|b| b.clone());
        }
    }
}

#[derive(Clone)]
pub struct CefBrowserWrapper {
    pub widget: Widget,
    area: DrawingArea,
    browser: Rc<RefCell<Option<Browser>>>,
    url: Rc<RefCell<String>>,
    title: Rc<RefCell<String>>,
    /// Raw X Display pointer, opened once during widget realize and
    /// kept alive for the lifetime of the wrapper. Used exclusively
    /// by `resize_cef_child_window` to call `XResizeWindow` on the
    /// CEF child window. Null means the widget hasn't been realized yet.
    x_display: Rc<RefCell<Option<*mut c_void>>>,
}

impl CefBrowserWrapper {
    pub fn new(url: &str) -> Result<Self, String> {
        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_size_request(640, 480);
        let widget: Widget = area.clone().upcast();

        let browser_slot: Rc<RefCell<Option<Browser>>> = Rc::new(RefCell::new(None));
        let x_display: Rc<RefCell<Option<*mut c_void>>> = Rc::new(RefCell::new(None));
        let wrapper = Self {
            widget,
            area: area.clone(),
            browser: browser_slot.clone(),
            url: Rc::new(RefCell::new(url.to_string())),
            title: Rc::new(RefCell::new(String::new())),
            x_display: x_display.clone(),
        };

        // Can't create the CEF browser until the widget is realized —
        // only then does it have a native X11 surface we can pull an
        // XID from. `connect_realize` fires once, the first time the
        // widget gets a GdkSurface.
        let url_owned = url.to_string();
        let browser_slot_realize = browser_slot.clone();
        let x_display_realize = x_display.clone();
        area.connect_realize(move |w| {
            create_cef_browser_for_widget(
                w,
                &url_owned,
                browser_slot_realize.clone(),
                x_display_realize.clone(),
            );
        });

        // CEF's windowed X11 child doesn't track its GTK parent's size
        // automatically the way it would under Win32/Cocoa — resize it
        // by hand on every size-allocate.
        let browser_slot_resize = browser_slot.clone();
        let x_display_resize = x_display.clone();
        area.connect_resize(move |_w, width, height| {
            if let Some(browser) = browser_slot_resize.borrow().as_ref() {
                if let Some(host) = browser.host() {
                    resize_cef_child_window(&host, width, height, x_display_resize.clone());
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
        self.browser
            .borrow()
            .as_ref()
            .map(|b| b.can_go_back() != 0)
            .unwrap_or(false)
    }

    pub fn can_go_forward(&self) -> bool {
        self.browser
            .borrow()
            .as_ref()
            .map(|b| b.can_go_forward() != 0)
            .unwrap_or(false)
    }

    pub fn get_url(&self) -> String {
        self.url.borrow().clone()
    }

    pub fn get_title(&self) -> String {
        self.title.borrow().clone()
    }

    pub fn is_loading(&self) -> bool {
        self.browser
            .borrow()
            .as_ref()
            .map(|b| b.is_loading() != 0)
            .unwrap_or(true)
    }

    /// Sets the dark/light color scheme by injecting a `:root { color-scheme }`
    /// CSS signal + background/text fallback via CEF's JS execution engine.
    /// Mirrors the approach used in `WebKitBrowserWrapper::set_color_scheme`
    /// so both engines behave identically for site chrome and extensions.
    pub fn set_color_scheme(&self, scheme: &str) {
        let scheme_str = if scheme == "dark" { "dark" } else { "light" };

        // CSS signal — `:root { color-scheme }` tells the site/extensions
        // what the preferred scheme is, same as WebKit's signal sheet.
        let signal_css = format!(r#":root {{ color-scheme: {}; }}"#, scheme_str);

        // Background/text fallback — same author-priority fallback as
        // WebKitBrowserWrapper, so non-responsive sites get sane defaults.
        let (bg, fg) = if scheme_str == "dark" {
            ("#1a1a1a", "#e6e6e6")
        } else {
            ("#ffffff", "#1a1a1a")
        };
        let fallback_css = format!(
            "html {{ background-color: {}; }}\nbody {{ color: {}; }}",
            bg, fg
        );

        let script = format!(
            "(function() {{\n\
             var style = document.createElement('style');\n\
             style.textContent = {signal_css_js} + '\\n' + {fallback_css_js};\n\
             (document.head || document.documentElement).appendChild(style);\n\
             }})()",
            signal_css_js = serde_json::value::to_string(&signal_css).unwrap(),
            fallback_css_js = serde_json::value::to_string(&fallback_css).unwrap(),
        );

        self.execute_js(&script);
    }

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

/// Opens the X Display from the widget's native surface and stores it
/// in `x_display`. CEF requires a live Display handle to resize its
/// child window, so we capture it here and share it with the resize
/// handler via `Rc`.
fn capture_x_display(widget: &DrawingArea, x_display: Rc<RefCell<Option<*mut c_void>>>) {
    let Some(native) = widget.native() else {
        eprintln!("[cef] capture_x_display: widget has no native surface");
        return;
    };
    let Some(surface) = native.surface() else {
        eprintln!("[cef] capture_x_display: native surface is None");
        return;
    };

    let x11_surface: Result<X11Surface, _> = surface.downcast();
    if x11_surface.is_err() {
        eprintln!(
            "[cef] capture_x_display: surface is not an X11Surface — \
             GDK_BACKEND=x11 may not be set, or Xwayland is not running. \
             CEF child window will not resize correctly."
        );
        return;
    };
    let x11_surface = x11_surface.unwrap();

    // `gdk_x11_surface_get_xdisplay` — the canonical way to get the
    // Xlib Display* from a gdk4-x11 surface. The Display is owned by
    // the surface and outlives the widget; we hold a copy of the
    // pointer only, which is safe for the lifetime of the wrapper.
    let display = gdk4_x11::X11Surface::get_xdisplay(&x11_surface) as *mut c_void;
    eprintln!("[cef] capture_x_display: display={:p}", display);
    *x_display.borrow_mut() = Some(display);
}

fn create_cef_browser_for_widget(
    widget: &DrawingArea,
    url: &str,
    slot: Rc<RefCell<Option<Browser>>>,
    x_display: Rc<RefCell<Option<*mut c_void>>>,
) {
    // Step 1: capture the X Display for later use in resize callbacks.
    capture_x_display(widget, x_display);

    // Step 2: get the XID of the GTK drawing-area window.
    let Some(native) = widget.native() else {
        eprintln!("[cef] widget realized but has no native surface — cannot embed");
        return;
    };
    let Some(surface) = native.surface() else {
        eprintln!("[cef] widget realized but native.surface() returned None");
        return;
    };

    let x11_surface = match surface.downcast::<X11Surface>() {
        Ok(s) => s,
        Err(_) => {
            eprintln!(
                "[cef] GDK surface is not an X11Surface. \
                 This means either GDK_BACKEND=x11 is not set, \
                 or Xwayland is not running. \
                 Iron on Wayland (Niri) requires Xwayland for CEF embedding. \
                 Try: GDK_BACKEND=x11 iron"
            );
            return;
        }
    };

    let xid: u64 = X11Surface::xid(&x11_surface);
    eprintln!(
        "[cef] create_cef_browser_for_widget: url={}, xid={}, widget_size={}x{}",
        url,
        xid,
        widget.allocated_width(),
        widget.allocated_height()
    );

    let alloc_w = widget.allocated_width().max(1) as i32;
    let alloc_h = widget.allocated_height().max(1) as i32;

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
        eprintln!(
            "[cef] browser_host_create_browser failed (returned 0).\n\
             \n\
             Likely causes:\n\
             1. CEF binaries not found — set CEF_PATH or ensure libcef.so \
             is in LD_LIBRARY_PATH.\n\
             2. CEF API version mismatch — cef-rs 151.8.0+151.3.24 \
             vs a different libcef version.\n\
             3. XID is invalid — GTK widget may not be fully realized.\n\
             \n\
             LD_LIBRARY_PATH=/path/to/cef/lib iron\n\
             CEF_PATH=/path/to/cef iron"
        );
    } else {
        eprintln!(
            "[cef] browser_host_create_browser returned {}, browser creation requested (async)",
            ok
        );
    }
}

/// Resizes CEF's X11 child window to match the GTK DrawingArea's current
/// allocation. CEF's windowed (non-OSR) Linux mode does not auto-track
/// a foreign parent widget's size, so we do it manually using the raw
/// Xlib `XResizeWindow` call — matching exactly what CEF's own GTK
/// samples do in `cefsimple_linux.cc`.
///
/// `host` provides the CEF child's X11 window handle (XID).
/// `x_display` is the Xlib `Display*` captured during widget realize.
fn resize_cef_child_window(
    host: &impl ImplBrowserHost,
    width: i32,
    height: i32,
    x_display: Rc<RefCell<Option<*mut c_void>>>,
) {
    let display_ptr = match x_display.borrow().copied() {
        Some(p) => p,
        None => {
            // Widget realized but we failed to capture the Display.
            // Don't spam — only warn once per resize flood.
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("[cef] resize_cef_child_window: no X Display (widget not realized yet?)");
            }
            return;
        }
    };

    // host.get_window_handle() returns the XID of the CEF child window
    // that CEF created as a child of the GTK parent XID we passed in
    // WindowInfo. This is the window that needs resizing.
    let cef_xid = host.get_window_handle();
    if cef_xid == 0 {
        // Browser may not be fully created yet — that's fine, skip.
        return;
    }

    // SAFETY: display_ptr is a valid Xlib Display* we captured from
    // gdk4_x11::X11Surface::get_xdisplay(). We hold it for the lifetime
    // of the CefBrowserWrapper which outlives these callbacks. Xlib is
    // thread-safe for display operations.
    let display = display_ptr as *mut xlib::Display;

    // XResizeWindow(display, window, width, height)
    // XResizeWindow is a macro in some x11 crate versions; call via
    // the underlying X11lib function pointer if the macro doesn't exist.
    let w = cef_xid as xlib::Window;
    let w_i32 = w as i32;
    let h_i32 = height as i32;
    let w_u32 = width as u32;
    let h_u32 = height as u32;

    // x11 2.x exposes XResizeWindow as a macro that expands to the raw Xlib
    // C function — safe to call directly. The `#[allow(static_mut_refs)]`
    // suppresses the clippy warning about aliased mutable static (the Display
    // pointer is genuinely shared across callbacks, which is normal for Xlib).
    #[allow(static_mut_refs)]
    unsafe {
        xlib::XResizeWindow(display, w, w_u32, h_u32);
    }

    eprintln!(
        "[cef] XResizeWindow: display={:p}, cef_window={}, size={}x{}",
        display, cef_xid, width, height
    );
}
