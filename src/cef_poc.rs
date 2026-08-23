// cef_poc.rs — Proof of concept: does CEF (via `wew`, off-screen rendering
// mode) actually composite into a plain GTK4 widget, with keyboard/mouse
// forwarding working, on Linux?
//
// This is deliberately a STANDALONE example, not wired into Iron's real
// compat.rs dispatch or webkit_browser.rs yet. Per the earlier scoping
// discussion: prove the pixel pipeline and input forwarding work in
// isolation before building the "swap engines per-domain" integration
// on top of it. If this doesn't work cleanly, that's the thing to find
// out now, in ~150 lines, not after wiring it into the full app.
//
// STATUS / WHAT'S VERIFIED VS. NOT:
//
//   Verified against wew 0.1.0's real, current docs.rs API (not memory):
//     - Runtime setup: MainThreadMessageLoop, RuntimeAttributesBuilder,
//       create_runtime, create_webview — matches wew's own official
//       example in its crate-level docs.
//     - WebView<WindowlessRenderWebView>::mouse(&MouseEvent),
//       ::keyboard(&KeyboardEvent), ::resize(u32, u32), ::focus(bool) —
//       all confirmed real methods with real signatures.
//     - WindowlessRenderWebViewHandler::on_frame exists as the pixel
//       delivery callback (confirmed from the webview module's own
//       documented description of WindowlessRenderWebView mode).
//
//   NOT verified — needs checking against wew's actual `Frame` struct
//   and `events` module before this will compile as-is:
//     - Frame's exact fields (pixel buffer, width, height, stride).
//       The pixel-copy code below is a best-effort sketch with the
//       shape I'd expect (a &[u8] buffer + dimensions), marked clearly.
//     - MouseEvent / KeyboardEvent's exact variant/constructor shape —
//       sketched based on what a CEF-style input event enum typically
//       looks like, not confirmed against wew::events directly.
//     - Whether `wew` needs a separately-downloaded CEF binary
//       distribution set via a CEF_ROOT-style env var at build time
//       (very likely, matching every other CEF Rust binding) — this
//       will need to be resolved before `cargo build` even links.
//
// Get this compiling and showing real pixels before doing anything else.

use gtk4::prelude::*;
use gtk4::{glib, Application, ApplicationWindow, EventControllerKey, GestureClick, Picture};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;

use wew::{
    runtime::{LogLevel, RuntimeHandler},
    webview::{WebViewAttributes, WebViewHandler, WebViewState, WindowlessRenderWebViewHandler},
    MainThreadMessageLoop, MessageLoopAbstract,
};

const POC_URL: &str = "https://claude.ai";
const POC_WIDTH: u32 = 1024;
const POC_HEIGHT: u32 = 768;

struct RuntimeObserver {
    tx: std::sync::mpsc::Sender<()>,
}

impl RuntimeHandler for RuntimeObserver {
    fn on_context_initialized(&self) {
        let _ = self.tx.send(());
    }
}

struct WebViewObserver;

impl WebViewHandler for WebViewObserver {
    fn on_state_change(&self, state: WebViewState) {
        if state == WebViewState::Close {
            std::process::exit(0);
        }
    }
}

/// Receives rendered frames from CEF and hands the raw pixels to the GTK
/// side via a channel, so the GTK main loop (which owns the Picture
/// widget) is the only thing that ever touches GTK objects — CEF's
/// on_frame callback almost certainly does NOT run on the GTK main
// thread, so crossing that boundary via a channel (rather than touching
/// widgets directly from this callback) is the safe pattern.
struct FrameObserver {
    frame_tx: std::sync::mpsc::Sender<Vec<u8>>,
}

impl WindowlessRenderWebViewHandler for FrameObserver {
    // SKETCH — NOT VERIFIED. `Frame`'s real field names/types need
    // confirming against wew::webview::Frame before this compiles.
    // The expected shape, based on how every other CEF OSR binding
    // exposes a frame, is something like a BGRA (or RGBA) byte buffer
    // plus width/height — but the exact accessor names here are a
    // placeholder, not something I've seen in the actual docs.
    fn on_frame(&self, frame: &wew::webview::Frame) {
        // TODO: replace with whatever Frame's real API turns out to be,
        // e.g. frame.buffer(), frame.data(), frame.pixels() — check
        // docs.rs/wew/latest/wew/webview/struct.Frame.html directly.
        let pixel_data: Vec<u8> = frame.as_bytes().to_vec();
        let _ = self.frame_tx.send(pixel_data);
    }
}

fn main() {
    // Subprocess check MUST come first — CEF spawns helper processes
    // (renderer, GPU, etc.) that re-exec this same binary; without this
    // early-exit, every helper process would instead try to run the
    // full GTK app logic below, which would be wrong and likely hang.
    if wew::is_subprocess() {
        wew::execute_subprocess();
        return;
    }

    let (frame_tx, frame_rx) = channel::<Vec<u8>>();
    let frame_rx = Arc::new(Mutex::new(frame_rx));

    let message_loop = MainThreadMessageLoop::default();
    let mut runtime_attributes_builder =
        message_loop.create_runtime_attributes_builder::<wew::WindowlessRenderWebView>();

    // NOT VERIFIED: cache path handling. wew's own example reads this
    // from a build-script-injected CACHE_PATH env var; for a real
    // integration this should be a real, writable directory (e.g.
    // under Iron's own config dir), not left as a placeholder.
    let cache_path = std::env::temp_dir().join("iron-cef-poc-cache");
    std::fs::create_dir_all(&cache_path).expect("failed to create CEF cache dir");
    let cache_path_str = cache_path.to_string_lossy().to_string();

    runtime_attributes_builder = runtime_attributes_builder
        .with_root_cache_path(&cache_path_str)
        .with_cache_path(&cache_path_str)
        .with_log_severity(LogLevel::Info);

    let (ctx_tx, ctx_rx) = channel();
    let runtime = runtime_attributes_builder
        .build()
        .create_runtime(RuntimeObserver { tx: ctx_tx })
        .expect("failed to create CEF runtime");

    let runtime_for_webview = runtime.clone(); // NOT VERIFIED: does Runtime implement Clone?

    thread::spawn(move || {
        // Block until CEF's context is actually ready — creating a
        // webview before this fires is a documented-elsewhere CEF
        // footgun (undefined behavior / silent failure), not specific
        // to wew.
        ctx_rx.recv().expect("runtime context init channel closed");

        let webview = runtime_for_webview
            .create_webview(
                POC_URL,
                WebViewAttributes::default(), // NOT VERIFIED: does this need explicit width/height here, or only via resize()?
                WebViewObserver,
            )
            .expect("failed to create webview");

        webview.resize(POC_WIDTH, POC_HEIGHT);
        webview.focus(true);

        // Keep both alive for the life of the thread — matches wew's
        // own example pattern (std::mem::forget) exactly, since
        // dropping either early tears down the browser.
        std::mem::forget(webview);
        std::mem::forget(runtime_for_webview);
    });

    // ---- GTK4 side ----
    let app = Application::builder()
        .application_id("com.akinus21.iron.cef-poc")
        .build();

    app.connect_activate(move |app| {
        let picture = Picture::new();
        picture.set_can_focus(true);
        picture.set_focusable(true);

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Iron — CEF PoC")
            .default_width(POC_WIDTH as i32)
            .default_height(POC_HEIGHT as i32)
            .child(&picture)
            .build();

        // Poll the frame channel on the GTK main loop via a timeout —
        // simplest correct way to move data from a non-GTK thread onto
        // the GTK thread without touching GTK objects off-thread. A
        // real integration would likely use glib::MainContext::channel
        // instead for lower latency; this is fine for "does this work
        // at all".
        let frame_rx_clone = frame_rx.clone();
        let picture_clone = picture.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            if let Ok(rx) = frame_rx_clone.try_lock() {
                if let Ok(pixels) = rx.try_recv() {
                    // NOT VERIFIED: exact pixel FORMAT (BGRA vs RGBA,
                    // premultiplied alpha or not) coming out of CEF —
                    // this affects which gdk::MemoryFormat to pass
                    // here. CEF's OSR default has historically been
                    // BGRA32; confirm against wew's actual output
                    // before trusting colors to look right.
                    let bytes = glib::Bytes::from(&pixels);
                    let texture = gtk4::gdk::MemoryTexture::new(
                        POC_WIDTH as i32,
                        POC_HEIGHT as i32,
                        gtk4::gdk::MemoryFormat::B8g8r8a8,
                        &bytes,
                        (POC_WIDTH * 4) as usize,
                    );
                    picture_clone.set_paintable(Some(&texture));
                }
            }
            glib::ControlFlow::Continue
        });

        // Keyboard forwarding — mirrors Iron's real, existing pattern
        // from main.rs (capture-phase EventControllerKey), except here
        // every key just gets forwarded to CEF rather than checked
        // against Iron's own command/hint-mode state first. A real
        // integration would keep Iron's existing controller as the
        // single source of truth and forward from THERE, not add a
        // second, competing controller like this PoC does for
        // simplicity.
        let key_ctl = EventControllerKey::new();
        // NOT VERIFIED: KeyboardEvent's real constructor/fields — this
        // is a placeholder shape, check wew::events::KeyboardEvent
        // directly before trusting it.
        key_ctl.connect_key_pressed(move |_, _keyval, _keycode, _modifier| {
            // TODO: webview.keyboard(&KeyboardEvent { ... });
            glib::Propagation::Proceed
        });
        picture.add_controller(key_ctl);

        // Mouse forwarding — same "not verified, sketch only" caveat
        // as keyboard above.
        let click_ctl = GestureClick::new();
        click_ctl.connect_pressed(move |_, _n_press, _x, _y| {
            // TODO: webview.mouse(&MouseEvent { ... });
        });
        picture.add_controller(click_ctl);

        window.present();
    });

    app.run();

    message_loop.block_run();
}
