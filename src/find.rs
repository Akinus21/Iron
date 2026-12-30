use std::cell::RefCell;
use std::rc::Rc;

use gtk4::{Align, Box as GtkBox, Button, Entry, EventControllerKey, Label, Orientation, gdk};
use gtk4::prelude::{WidgetExt, EditableExt, EntryExt, BoxExt, ButtonExt, ListModelExt};
use crate::config::Config;
use crate::engine::Browser;

const MAX_MATCH_COUNT: u32 = 1000;

pub struct FindOverlay {
    pub active: bool,
    pub entry: Option<gtk4::Entry>,
    container: Option<GtkBox>,
    match_label: Option<Label>,
    current_search: Option<String>,
    /// A handle to the owning `Rc<RefCell<FindOverlay>>`, so the
    /// entry's key controller can deactivate the overlay properly
    /// (the controller outlives the `activate` call that created
    /// it, and `deactivate` needs `&mut self`). Set once by
    /// `bind` right after construction.
    self_ref: Option<Rc<RefCell<FindOverlay>>>,
}

impl FindOverlay {
    pub fn new() -> Self {
        FindOverlay {
            active: false,
            entry: None,
            container: None,
            match_label: None,
            current_search: None,
            self_ref: None,
        }
    }

    /// Record the owning handle (see `self_ref`). Called once by
    /// the window that creates the overlay.
    pub fn bind(&mut self, self_ref: Rc<RefCell<FindOverlay>>) {
        self.self_ref = Some(self_ref);
    }

    pub fn activate(
        &mut self,
        overlay: &gtk4::Overlay,
        browser: &Browser,
        config: Rc<RefCell<Config>>,
    ) {
        if self.active {
            if let Some(entry) = &self.entry {
                entry.grab_focus();
            }
            return;
        }

        let container = GtkBox::new(Orientation::Horizontal, 8);
        container.add_css_class("toolbar");
        container.set_margin_top(8);
        container.set_margin_start(8);
        container.set_margin_end(8);
        container.set_halign(Align::Start);
        container.set_valign(Align::Start);

        let entry = Entry::new();
        entry.set_placeholder_text(Some("Find in page..."));
        entry.set_width_chars(24);
        entry.add_css_class("monospace");
        container.append(&entry);

        let match_label = Label::new(Some("0 matches"));
        match_label.add_css_class("caption");
        match_label.add_css_class("monospace");
        container.append(&match_label);

        let prev_btn = Button::with_label("◀");
        prev_btn.add_css_class("flat");
        container.append(&prev_btn);

        let next_btn = Button::with_label("▶");
        next_btn.add_css_class("flat");
        container.append(&next_btn);

        let close_btn = Button::with_label("✕");
        close_btn.add_css_class("flat");
        container.append(&close_btn);

        let browser_search = browser.clone();
        let match_lbl = match_label.clone();
        entry.connect_changed(move |e| {
            let text = e.text().to_string();
            if text.is_empty() {
                browser_search.stop_finding();
                match_lbl.set_text("0 matches");
            } else {
                browser_search.find(&text, true, false);
                match_lbl.set_text("Finding...");
            }
        });

        let browser_enter = browser.clone();
        entry.connect_activate(move |_| {
            browser_enter.search_next();
        });

        // Entry-local key handling. The window-level find
        // shortcuts sit behind the webview focus gate, so while
        // this entry holds focus they never fire — Escape-to-close
        // was effectively dead while typing in find (pre-existing,
        // all modes). This controller owns the keys the entry
        // itself doesn't need:
        //   Escape → close (all modes, mirroring the close
        //     button: stop the search and deactivate properly).
        //   Gamepad mode only: Up → previous match, Down → next
        //     match, Ctrl+I (RT) → next match. Slash is NOT
        //     repurposed here — it is a legitimate find character.
        let entry_ctl = EventControllerKey::new();
        entry.add_controller(entry_ctl.clone());
        let browser_keys = browser.clone();
        let overlay_keys = overlay.clone();
        let self_keys = self.self_ref.clone();
        entry_ctl.connect_key_pressed(move |_, keyval, _, modifier| {
            let gamepad = config.borrow().gamepad_mode_enabled();
            match keyval {
                gdk::Key::Escape => {
                    browser_keys.stop_finding();
                    if let Some(rc) = &self_keys {
                        rc.borrow_mut().deactivate(&overlay_keys);
                    }
                    glib::Propagation::Stop
                }
                // The pad's vertical inputs in the Iron layer:
                // stick Home/End and D-pad PageUp/PageDown ride
                // along with the arrow keys.
                gdk::Key::Up | gdk::Key::Home | gdk::Key::Page_Up if gamepad => {
                    browser_keys.find("", false, false); // previous
                    glib::Propagation::Stop
                }
                gdk::Key::Down | gdk::Key::End | gdk::Key::Page_Down if gamepad => {
                    browser_keys.find("", true, false); // next
                    glib::Propagation::Stop
                }
                _ if crate::is_ctrl_i(keyval, modifier)
                    && crate::overlay_nav::route_ctrl_i(gamepad, false, true)
                        == crate::overlay_nav::CtrlIRoute::OverlayConfirm =>
                {
                    browser_keys.find("", true, false); // next
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });

        let browser_next = browser.clone();
        next_btn.connect_clicked(move |_| {
            browser_next.find("", true, false); // next
        });

        let browser_prev = browser.clone();
        prev_btn.connect_clicked(move |_| {
            browser_prev.find("", false, false); // previous
        });

        let container_close = container.clone();
        let browser_close = browser.clone();
        close_btn.connect_clicked(move |_| {
            browser_close.stop_finding();
            container_close.unparent();
            crate::overlay_marker::release("find");
        });

        overlay.add_overlay(&container);
        // The find bar is a pad-navigation surface while it is
        // up (overlay_marker): mark it before the entry takes
        // focus so the OSK does not auto-show over it.
        crate::overlay_marker::acquire("find");
        entry.grab_focus();

        self.container = Some(container);
        self.match_label = Some(match_label);
        self.entry = Some(entry);
        self.active = true;
    }

    pub fn deactivate(
        &mut self,
        _overlay: &gtk4::Overlay,
    ) {
        if let Some(container) = self.container.take() {
            container.unparent();
        }
        crate::overlay_marker::release("find");
        self.match_label = None;
        self.entry = None;
        self.current_search = None;
        self.active = false;
    }

    pub fn search_next(&self) {
        // TODO: Implement CEF search next
        if let Some(entry) = &self.entry {
            entry.grab_focus();
        }
    }

    pub fn search_previous(&self) {
        // Similar to search_next but backwards
        self.search_next();
    }
}
