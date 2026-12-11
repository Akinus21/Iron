//! Reusable native host interfaces: the seams a future extension
//! framework would bind to (see docs/extensions-seams.md).
//!
//! Everything here is extension-SAFE by construction: a fuzzy
//! picker over caller-supplied strings, native message and
//! confirmation overlays, and a "run blocking work off the GTK
//! thread, deliver the result on it" bridge. Nothing here knows
//! about credentials, processes, or the filesystem, and callers
//! that do (autofill) keep that knowledge on their side of the
//! line. Extracted only where a real feature needed it; this is
//! not a speculative framework.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{
    gdk, Align, Box as GtkBox, Button, Entry, EventControllerKey, Label, ListBox, ListBoxRow,
    Orientation, Overlay, ScrolledWindow, SelectionMode,
};

type Once = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

fn once<F: FnOnce() + 'static>(f: F) -> Once {
    Rc::new(RefCell::new(Some(Box::new(f))))
}

fn fire(slot: &Once) {
    if let Some(f) = slot.borrow_mut().take() {
        f();
    }
}

/// Run `work` on a background thread and deliver its result to
/// `done` on the GTK main thread. The main loop is polled with a
/// short timer rather than blocked; a panicked worker simply
/// never delivers (its own error handling is the caller's job,
/// and Iron's callers return `Result`).
pub fn spawn_blocking<T, W, D>(work: W, done: D)
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    D: FnOnce(T) + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel::<T>();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let done = Rc::new(RefCell::new(Some(done)));
    glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
        Ok(value) => {
            if let Some(done) = done.borrow_mut().take() {
                done(value);
            }
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

fn overlay_card(overlay: &Overlay, title: &str) -> (GtkBox, GtkBox) {
    let full = GtkBox::new(Orientation::Vertical, 0);
    full.add_css_class("command-overlay");
    full.add_css_class("background");
    full.set_halign(Align::Fill);
    full.set_valign(Align::Fill);
    full.set_focusable(true);

    let card = GtkBox::new(Orientation::Vertical, 10);
    card.set_margin_top(48);
    card.set_margin_start(80);
    card.set_margin_end(80);
    card.set_margin_bottom(32);
    card.set_vexpand(true);

    let title_lbl = Label::new(Some(title));
    title_lbl.add_css_class("title-1");
    title_lbl.set_halign(Align::Start);
    card.append(&title_lbl);
    full.append(&card);
    overlay.add_overlay(&full);
    (full, card)
}

/// A native message the page cannot spoof or dismiss. Escape,
/// Enter, or the button closes it.
pub fn show_message<F: FnOnce() + 'static>(
    overlay: &Overlay,
    title: &str,
    body: &str,
    on_close: F,
) {
    let (full, card) = overlay_card(overlay, title);
    let body_lbl = Label::new(Some(body));
    body_lbl.set_halign(Align::Start);
    body_lbl.set_wrap(true);
    body_lbl.set_xalign(0.0);
    card.append(&body_lbl);

    let ok = Button::with_label("OK");
    ok.add_css_class("suggested-action");
    ok.set_halign(Align::Start);
    card.append(&ok);

    let on_close = once(on_close);
    let close = {
        let full = full.clone();
        let on_close = on_close.clone();
        move || {
            full.unparent();
            fire(&on_close);
        }
    };
    let close_btn = close.clone();
    ok.connect_clicked(move |_| close_btn());
    let keys = EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape || key == gdk::Key::Return || key == gdk::Key::KP_Enter {
            close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    full.add_controller(keys);
    ok.grab_focus();
}

/// A native yes/no where NO is the focused default, so a reflexive
/// Enter never confirms the dangerous thing.
pub fn show_confirmation<C, X>(
    overlay: &Overlay,
    title: &str,
    body: &str,
    confirm_label: &str,
    on_confirm: C,
    on_cancel: X,
) where
    C: FnOnce() + 'static,
    X: FnOnce() + 'static,
{
    let (full, card) = overlay_card(overlay, title);
    let body_lbl = Label::new(Some(body));
    body_lbl.set_halign(Align::Start);
    body_lbl.set_wrap(true);
    body_lbl.set_xalign(0.0);
    card.append(&body_lbl);

    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.set_margin_top(12);
    let cancel = Button::with_label("Cancel");
    cancel.add_css_class("suggested-action");
    let confirm = Button::with_label(confirm_label);
    confirm.add_css_class("destructive-action");
    row.append(&cancel);
    row.append(&confirm);
    card.append(&row);

    let on_confirm = once(on_confirm);
    let on_cancel = once(on_cancel);
    {
        let full = full.clone();
        let on_cancel = on_cancel.clone();
        cancel.connect_clicked(move |_| {
            full.unparent();
            fire(&on_cancel);
        });
    }
    {
        let full = full.clone();
        let on_confirm = on_confirm.clone();
        confirm.connect_clicked(move |_| {
            full.unparent();
            fire(&on_confirm);
        });
    }
    let keys = EventControllerKey::new();
    {
        let full = full.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                full.unparent();
                fire(&on_cancel);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    full.add_controller(keys);
    cancel.grab_focus();
}

/// One row in a fuzzy picker. `pinned` rows (for autofill: items
/// matching the current site) sort first and get a ranking bonus,
/// and are marked so the user can see why.
#[derive(Debug, Clone)]
pub struct PickerItem {
    pub primary: String,
    pub secondary: String,
    pub search_text: String,
    pub pinned: bool,
}

/// Rank picker items for a query: pinned first on an empty query,
/// fuzzy score (plus a pinned bonus) otherwise. Returns indices
/// into the original list, so callers keep their own data.
pub fn rank_picker_items(items: &[PickerItem], query: &str, limit: usize) -> Vec<usize> {
    if query.trim().is_empty() {
        let mut idx: Vec<usize> = (0..items.len()).collect();
        idx.sort_by_key(|&i| !items[i].pinned);
        idx.truncate(limit);
        return idx;
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let s = crate::fuzzy::score(query, &item.search_text);
            (if s > 0 && item.pinned { s + 250 } else { s }, i)
        })
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).take(limit).collect()
}

/// The original-list index Enter should pick, given the visible
/// (ranked) rows and the highlighted row. None when nothing is
/// visible; a stale highlight past the end also picks nothing
/// rather than guessing.
pub fn chosen_picker_index(visible: &[usize], selected: i32) -> Option<usize> {
    visible.get(selected.max(0) as usize).copied()
}

/// A keyboard-first fuzzy picker in Iron's command-palette style:
/// type to filter, arrows to move, Enter to pick, Escape to walk
/// away. `on_pick` receives the index into `items`.
pub fn show_picker<P, X>(
    overlay: &Overlay,
    title: &str,
    placeholder: &str,
    items: Vec<PickerItem>,
    on_pick: P,
    on_cancel: X,
) where
    P: FnOnce(usize) + 'static,
    X: FnOnce() + 'static,
{
    let (full, card) = overlay_card(overlay, title);

    let entry = Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.add_css_class("command-entry");
    card.append(&entry);

    let col = GtkBox::new(Orientation::Vertical, 4);
    col.add_css_class("command-col");
    col.set_vexpand(true);
    let list = ListBox::new();
    list.set_selection_mode(SelectionMode::None);
    let scroll = ScrolledWindow::builder().vexpand(true).child(&list).build();
    col.append(&scroll);
    card.append(&col);

    let hint = Label::new(Some(
        "Type to filter · ↑/↓ navigate · Enter pick · Esc cancel",
    ));
    hint.add_css_class("caption");
    hint.add_css_class("command-help");
    card.append(&hint);

    let items = Rc::new(items);
    let visible: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let selected = Rc::new(Cell::new(0i32));

    let rebuild = {
        let items = items.clone();
        let visible = visible.clone();
        let selected = selected.clone();
        let list = list.clone();
        Rc::new(move |query: &str| {
            let ranked = rank_picker_items(&items, query, 60);
            *visible.borrow_mut() = ranked.clone();
            selected.set(0);
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            for (row_idx, &item_idx) in ranked.iter().enumerate() {
                let item = &items[item_idx];
                let row = ListBoxRow::new();
                let h = GtkBox::new(Orientation::Horizontal, 6);
                h.set_margin_top(3);
                h.set_margin_bottom(3);
                h.set_margin_start(8);
                h.set_margin_end(8);
                let marker = Label::new(Some(if item.pinned { "★" } else { "" }));
                marker.add_css_class("command-help");
                marker.set_valign(Align::Start);
                h.append(&marker);
                let v = GtkBox::new(Orientation::Vertical, 2);
                let primary = Label::new(Some(&item.primary));
                primary.add_css_class("command-row-small");
                primary.set_halign(Align::Start);
                v.append(&primary);
                if !item.secondary.is_empty() {
                    let secondary = Label::new(Some(&item.secondary));
                    secondary.add_css_class("command-help");
                    secondary.set_halign(Align::Start);
                    v.append(&secondary);
                }
                h.append(&v);
                row.set_child(Some(&h));
                if row_idx == 0 {
                    row.add_css_class("command-selected");
                }
                list.append(&row);
            }
            if ranked.is_empty() {
                let row = ListBoxRow::new();
                let lbl = Label::new(Some("No matches"));
                lbl.add_css_class("command-help");
                lbl.set_margin_top(6);
                lbl.set_margin_bottom(6);
                lbl.set_margin_start(8);
                lbl.set_halign(Align::Start);
                row.set_child(Some(&lbl));
                list.append(&row);
            }
        })
    };
    rebuild("");

    {
        let rebuild = rebuild.clone();
        entry.connect_changed(move |e| rebuild(&e.text()));
    }

    let on_pick: Rc<RefCell<Option<Box<dyn FnOnce(usize)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_pick))));
    let on_cancel = once(on_cancel);

    // Picking the highlighted row, shared by the two ways Enter
    // can arrive (see connect_activate below). The on_pick slot
    // is taken on first use, so even if both somehow fire for one
    // keypress, the callback runs exactly once.
    let pick_highlighted: Rc<dyn Fn()> = {
        let full = full.clone();
        let visible = visible.clone();
        let selected = selected.clone();
        let on_pick = on_pick.clone();
        Rc::new(move || {
            if let Some(idx) = chosen_picker_index(&visible.borrow(), selected.get()) {
                full.unparent();
                if let Some(f) = on_pick.borrow_mut().take() {
                    f(idx);
                }
            }
        })
    };

    // Enter MUST come through the Entry's "activate" signal, not
    // the key controller below. A GtkEntry's internal GtkText
    // holds the real focus and consumes Return/KP_Enter itself,
    // turning it into "activate" — a bubble-phase
    // EventControllerKey on the Entry never sees the keypress at
    // all. That was the v0.0.302 autofill bug, live on Gabriel's
    // machine: arrows and Escape (which GtkText does not
    // consume) reached the controller fine, Enter did nothing.
    // The command palette and find bar already knew this; both
    // execute on connect_activate. The Return arm in the key
    // controller stays only as a fallback for focus states where
    // the text child is not the target.
    {
        let pick = pick_highlighted.clone();
        entry.connect_activate(move |_| pick());
    }

    let keys = EventControllerKey::new();
    {
        let full = full.clone();
        let list = list.clone();
        let scroll = scroll.clone();
        let visible = visible.clone();
        let selected = selected.clone();
        let pick_highlighted = pick_highlighted.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let count = visible.borrow().len() as i32;
            let highlight = |sel: i32| {
                let mut i = 0;
                while let Some(row) = list.row_at_index(i) {
                    if i == sel {
                        row.add_css_class("command-selected");
                        // Keep the selection on screen.
                        let adj = scroll.vadjustment();
                        let y = row.allocation().y() as f64;
                        let h = row.allocation().height() as f64;
                        if y < adj.value() {
                            adj.set_value(y);
                        } else if y + h > adj.value() + adj.page_size() {
                            adj.set_value(y + h - adj.page_size());
                        }
                    } else {
                        row.remove_css_class("command-selected");
                    }
                    i += 1;
                }
            };
            match key {
                gdk::Key::Escape => {
                    full.unparent();
                    fire(&on_cancel);
                    glib::Propagation::Stop
                }
                gdk::Key::Down if count > 0 => {
                    let sel = if selected.get() >= count - 1 {
                        0
                    } else {
                        selected.get() + 1
                    };
                    selected.set(sel);
                    highlight(sel);
                    glib::Propagation::Stop
                }
                gdk::Key::Up if count > 0 => {
                    let sel = if selected.get() <= 0 {
                        count - 1
                    } else {
                        selected.get() - 1
                    };
                    selected.set(sel);
                    highlight(sel);
                    glib::Propagation::Stop
                }
                // Fallback only: with the Entry focused, GtkText
                // consumes Return and "activate" (above) does
                // the picking before this controller could run.
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                    pick_highlighted();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
    }
    entry.add_controller(keys);
    entry.grab_focus();
}

/// A transient "working on it" overlay for blocking calls that
/// legitimately take a moment (a vault unlock, say). Returns the
/// widget; unparent it when the work lands. No spinner animation
/// to babysit, no way for the page to imitate it.
pub fn show_busy(overlay: &Overlay, title: &str, body: &str) -> GtkBox {
    let (full, card) = overlay_card(overlay, title);
    let body_lbl = Label::new(Some(body));
    body_lbl.set_halign(Align::Start);
    body_lbl.set_wrap(true);
    body_lbl.set_xalign(0.0);
    card.append(&body_lbl);
    full.grab_focus();
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(primary: &str, pinned: bool) -> PickerItem {
        PickerItem {
            primary: primary.into(),
            secondary: String::new(),
            search_text: primary.into(),
            pinned,
        }
    }

    #[test]
    fn picker_empty_query_puts_pinned_first() {
        let items = vec![
            item("alpha", false),
            item("beta", true),
            item("gamma", false),
        ];
        assert_eq!(rank_picker_items(&items, "", 10), vec![1, 0, 2]);
    }

    #[test]
    fn picker_enter_picks_highlighted_original_index() {
        // Ranked rows are indices into the caller's list; Enter
        // must hand back the original index, not the row number.
        let visible = vec![4, 1, 7];
        assert_eq!(chosen_picker_index(&visible, 0), Some(4));
        assert_eq!(chosen_picker_index(&visible, 2), Some(7));
        assert_eq!(chosen_picker_index(&visible, -1), Some(4));
        assert_eq!(chosen_picker_index(&visible, 3), None);
        assert_eq!(chosen_picker_index(&[], 0), None);
    }

    #[test]
    fn picker_query_filters_and_ranks() {
        let items = vec![
            item("github", false),
            item("gitlab", true),
            item("mail", false),
        ];
        let ranked = rank_picker_items(&items, "git", 10);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0], 1, "pinned bonus should win a tie-ish match");
        assert!(rank_picker_items(&items, "zzzz", 10).is_empty());
    }
}
