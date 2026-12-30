//! Overlay presence markers for the handheld OSK bridge.
//!
//! Iron's own overlays (the command palette, settings, the find
//! bar) are pad-navigation surfaces: while one is up, Iron owns
//! the pad. But each overlay's entry claims text input, so the
//! seat's input-method bridge in Tongs auto-shows the on-screen
//! keyboard over it — and while the OSK is up, IT captures the
//! pad (stick steps keys, RT types a letter) until the user
//! dismisses it with View. The Dec 29 pad-only audit flagged
//! that capture as a core disjointedness: every overlay open
//! silently changed what the pad meant, with nothing on screen
//! saying so.
//!
//! The contract: while one of these overlays is open, Iron
//! keeps a per-surface marker file in `$XDG_RUNTIME_DIR`
//! (`iron-overlay-<surface>`). Tongs' imbridge glue checks for
//! any marker while Iron is the focused app and suppresses
//! auto-show (an auto-owned show already up is taken down; a
//! manual show is never touched). The markers are per-surface
//! rather than one refcounted file so every teardown path —
//! and there are several, per surface — can release
//! unconditionally without pairing bookkeeping: removing a
//! marker that isn't there is a no-op.
//!
//! Deliberately NOT marked: the 1Password picker (typing the
//! vault password on the OSK is its intended input path) and
//! the history overlay (it has no text entry, so it never
//! claims text input and never triggers auto-show).

use std::path::PathBuf;

/// The surfaces that carry markers. Tongs checks for exactly
/// these names; the two sides are a matched pair.
pub const SURFACES: [&str; 3] = ["palette", "settings", "find"];

fn marker_path(surface: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(dir).join(format!("iron-overlay-{surface}")))
}

/// Mark `surface`'s overlay as open. Called when the overlay is
/// added, BEFORE it grabs focus, so the marker already exists
/// when the text-input activation reaches Tongs.
pub fn acquire(surface: &str) {
    if let Some(path) = marker_path(surface) {
        let _ = std::fs::write(path, b"");
    }
}

/// Mark `surface`'s overlay as closed. Safe to call from any
/// teardown path, including ones that turn out not to have been
/// the last (see the module docs on per-surface files).
pub fn release(surface: &str) {
    if let Some(path) = marker_path(surface) {
        let _ = std::fs::remove_file(path);
    }
}

/// Remove every surface marker. Called once at startup: a
/// previous Iron process may have died with an overlay open,
/// and a stale marker would suppress the OSK for a whole
/// session (Tongs only consults the markers while Iron is
/// focused, but that is exactly when it matters).
pub fn clear_all() {
    for surface in SURFACES {
        release(surface);
    }
}
