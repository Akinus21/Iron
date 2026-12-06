use std::cell::RefCell;
use std::rc::Rc;

use gio::{Notification, prelude::*};
use gtk4::prelude::*;
use webkit6::{Download, NetworkSession};

pub struct DownloadItem {
    pub filename: String,
    pub path: String,
    pub done: bool,
    pub failed: bool,
    pub progress: f64,
}

pub struct DownloadManager {
    pub items: Vec<DownloadItem>,
}

impl DownloadManager {
    pub fn new() -> Self {
        DownloadManager { items: Vec::new() }
    }

    /// Attach to the `NetworkSession` to receive download-started signals.
    /// `parent_window` is used to show the native "Save File" picker for
    /// each download's destination.
    pub fn attach(
        session: &NetworkSession,
        mgr: Rc<RefCell<DownloadManager>>,
        browser: &crate::webkit_browser::WebKitBrowserWrapper,
        parent_window: &(impl gtk4::prelude::IsA<gtk4::Window> + Clone),
    ) {
        let mgr_clone = mgr.clone();
        let browser_clone = browser.clone();
        // Upcast once here to a concrete gtk4::Window so it can be
        // stored/cloned into closures below with a definite type —
        // the generic `impl IsA<Window>` parameter only exists for
        // this call site's convenience (accepting adw::ApplicationWindow
        // directly, no explicit caller-side upcast needed).
        let window_clone = parent_window.clone().upcast::<gtk4::Window>();
        session.connect_download_started(move |_session, dl| {
            browser_clone.go_back();
            DownloadManager::handle_download(dl, mgr_clone.clone(), window_clone.clone());
        });
        eprintln!("Download handler attached");
    }

    fn handle_download(dl: &Download, mgr: Rc<RefCell<DownloadManager>>, parent_window: gtk4::Window) {
        eprintln!("[Download] handle_download called for {}", dl.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default());
        dl.set_allow_overwrite(true);

        let mgr_decide = mgr.clone();
        dl.connect_decide_destination(move |dl, suggested| {
            eprintln!("[Download] decide_destination: suggested={}", suggested);
            let filename = sanitize_filename(suggested);
            let downloads = dirs::download_dir()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());

            // decide-destination is a synchronous WebKit signal, but
            // showing a file picker is inherently async. Per WebKit's
            // documented pattern for this: return `true` here (meaning
            // "I'm handling this — don't apply your default behavior"),
            // and call dl.set_destination() later, whenever the async
            // dialog actually resolves. The download stays pending (not
            // writing anywhere) until set_destination() is called.
            //
            // The picker is a GtkFileChooserNative, not the classic
            // FileChooserDialog widget this used before: the native
            // dialog routes through xdg-desktop-portal (main() sets
            // GTK_USE_PORTAL=1 before GTK initializes), so the
            // desktop's configured FileChooser backend — the system
            // default picker — is what opens, with GTK's widget as the
            // native dialog's own fallback when no portal exists. The
            // spawned future owns the dialog (a plain GObject, not a
            // toplevel window GTK keeps alive) until it resolves.
            let dialog = gtk4::FileChooserNative::new(
                Some("Save File"),
                Some(&parent_window),
                gtk4::FileChooserAction::Save,
                Some("Save"),
                Some("Cancel"),
            );
            dialog.set_current_name(&filename);
            let _ = dialog.set_current_folder(Some(&gio::File::for_path(&downloads)));

            let mgr_save = mgr_decide.clone();
            let dl_save = dl.clone();
            let filename_for_fallback = filename.clone();
            glib::MainContext::default().spawn_local(async move {
                let response = dialog.run_future().await;
                if response == gtk4::ResponseType::Accept {
                    if let Some(path) = dialog.file().and_then(|f| f.path()) {
                        let dest_str = path.to_string_lossy().to_string();
                        let final_filename = path
                            .file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_else(|| filename_for_fallback.clone());
                        dl_save.set_destination(&dest_str);
                        eprintln!("[Download] destination set to: {}", dest_str);
                        let item = DownloadItem {
                            filename: final_filename,
                            path: dest_str,
                            done: false,
                            failed: false,
                            progress: 0.0,
                        };
                        mgr_save.borrow_mut().items.push(item);
                    } else {
                        eprintln!("[Download] picked file has no path — cancelling");
                        dl_save.cancel();
                    }
                } else {
                    eprintln!("[Download] save dialog cancelled");
                    dl_save.cancel();
                }
                dialog.destroy();
            });

            true
        });

        let mgr_progress = mgr.clone();
        dl.connect_estimated_progress_notify(move |dl| {
            let progress = dl.estimated_progress();
            eprintln!("[Download] progress: {:.2}%", progress * 100.0);
            if let Some(item) = mgr_progress.borrow_mut().items.last_mut() {
                item.progress = progress;
            }
        });

        let mgr_finished = mgr.clone();
        dl.connect_finished(move |dl| {
            eprintln!("[Download] finished");
            if let Some(item) = mgr_finished.borrow_mut().items.last_mut() {
                item.done = true;
                item.progress = 1.0;
                let path = item.path.clone();
                let filename = item.filename.clone();
                notify_download_complete(&filename, &path);
            }
            let _ = dl;
        });

        let mgr_failed = mgr.clone();
        dl.connect_failed(move |_dl, error| {
            eprintln!("[Download] failed: {}", error);
            if let Some(item) = mgr_failed.borrow_mut().items.last_mut() {
                item.failed = true;
            }
        });
    }

    pub fn recent(&self, limit: usize) -> Vec<&DownloadItem> {
        self.items
            .iter()
            .rev()
            .filter(|i| i.done && !i.failed)
            .take(limit)
            .collect()
    }
}

fn notify_download_complete(filename: &str, path: &str) {
    let app = gio::Application::default();
    let Some(ref app) = app else {
        return;
    };

    let notif = Notification::new(&format!("Download complete: {}", filename));
    notif.set_body(Some(&format!("Saved to {}", path)));
    notif.set_priority(gio::NotificationPriority::Normal);

    let folder = std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());
    let target = glib::Variant::from(folder.as_str());
    notif.add_button_with_target_value(
        "Open folder",
        "app.open-folder",
        Some(&target),
    );

    app.send_notification(Some("iron-download"), &notif);
}

pub fn open_folder(path: &str) {
    let folder = std::path::Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());
    let _ = std::process::Command::new("xdg-open")
        .arg(&folder)
        .spawn();
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            _ => c,
        })
        .collect()
}

fn uniquify(path: &std::path::Path) -> std::path::PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s))
        .unwrap_or_default();
    let parent = path.parent().unwrap_or(std::path::Path::new("."));

    for n in 1..=9999 {
        let candidate = parent.join(format!("{} ({}){}", stem, n, ext));
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}