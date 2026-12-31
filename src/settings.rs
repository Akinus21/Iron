use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::ListModel;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Entry, EventControllerKey, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow, gdk, glib};

use crate::config::{Config, KeyBinding};
use crate::overlay_nav::{ColumnNav, StopKind};

const PROTECTED_ACTIONS: [&str; 2] = ["hint", "command"];

/// What `show_settings_overlay` hands back: the overlay widget
/// itself, plus the gamepad navigation state the window-level
/// key handler consults (for the Escape ladder) while the
/// overlay is open.
pub struct SettingsOverlay {
    pub root: GtkBox,
    pub nav: Rc<RefCell<SettingsNav>>,
}

/// One navigable control in the settings overlay — a "stop" on
/// the gamepad navigation route through the settings column.
struct Stop {
    kind: StopKind,
    widget: gtk4::Widget,
}

/// Collect the settings stops in document order by walking the
/// content tree: the first Switch / DropDown / Entry / Button at
/// each branch, in the order the sections were built. That
/// order is the designed route (Window Sleep switch → Color
/// Scheme dropdown → Home Page entry + Save → Search Engine
/// dropdown → Linkding entries + Save → 1Password switch →
/// op-path entry + Save → Gamepad Mode switch → keybinding
/// Remove buttons → Add-Binding entries + Add). A stop's own
/// internals are never stops (an Entry's text widget, a
/// DropDown's arrow), so the walk stops descending at a match.
fn collect_stops(content: &GtkBox) -> Vec<Stop> {
    fn walk(widget: &gtk4::Widget, out: &mut Vec<Stop>) {
        let kind = if widget.downcast_ref::<gtk4::Switch>().is_some() {
            Some(StopKind::Switch)
        } else if widget.downcast_ref::<gtk4::DropDown>().is_some() {
            Some(StopKind::DropDown)
        } else if widget.downcast_ref::<gtk4::Entry>().is_some() {
            Some(StopKind::Entry)
        } else if widget.downcast_ref::<gtk4::Button>().is_some() {
            Some(StopKind::Button)
        } else {
            None
        };
        if let Some(kind) = kind {
            out.push(Stop { kind, widget: widget.clone() });
            return;
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            walk(&c, out);
            child = c.next_sibling();
        }
    }
    let mut out = Vec::new();
    let mut child = content.first_child();
    while let Some(c) = child {
        walk(&c, &mut out);
        child = c.next_sibling();
    }
    out
}

/// Scroll the settings view just enough that `widget` (inside
/// `content`) is visible — the settings analogue of the
/// palette's scroll-into-view.
fn scroll_widget_into_view(scroll: &ScrolledWindow, content: &GtkBox, widget: &gtk4::Widget) {
    if widget.height() <= 0 {
        return;
    }
    let Some(pt) = widget.compute_point(content, &gtk4::graphene::Point::new(0.0, 0.0)) else {
        return;
    };
    let y = pt.y() as f64;
    let h = widget.height() as f64;
    let adj = scroll.vadjustment();
    let page = adj.page_size();
    let cur = adj.value();
    if y < cur {
        adj.set_value(y);
    } else if y + h > cur + page {
        adj.set_value(y + h - page);
    }
}

/// Gamepad navigation state for the settings overlay: a stop
/// list with a highlight, plus the text sub-state an Entry stop
/// enters on Confirm. Motion alone never changes a value; only
/// Confirm acts, and it acts the way a click would (see
/// overlay_nav::stop_confirm). With gamepad mode off none of
/// this is consulted and the overlay behaves exactly as before.
pub struct SettingsNav {
    nav: ColumnNav,
    stops: Vec<Stop>,
    in_text: bool,
    highlighted: Option<gtk4::Widget>,
    root: GtkBox,
    scroll: ScrolledWindow,
    content: GtkBox,
    close: Option<Rc<dyn Fn()>>,
}

impl SettingsNav {
    fn new(root: GtkBox, scroll: ScrolledWindow, content: GtkBox) -> Self {
        SettingsNav {
            nav: ColumnNav::new(0),
            stops: Vec::new(),
            in_text: false,
            highlighted: None,
            root,
            scroll,
            content,
            close: None,
        }
    }

    /// Whether an Entry stop's text sub-state is active (the
    /// entry holds real focus and typing goes to it).
    pub fn in_text(&self) -> bool {
        self.in_text
    }

    /// The close callback, installed by the caller (it owns the
    /// overlay bookkeeping). Gamepad Back in row navigation
    /// closes through here.
    pub fn set_close(&mut self, close: Rc<dyn Fn()>) {
        self.close = Some(close);
    }

    /// Leave the text sub-state: focus returns to the overlay
    /// root, so key routing is row navigation again. The entry
    /// keeps the highlight — it is still the current stop.
    pub fn exit_text(&mut self) {
        self.in_text = false;
        self.root.grab_focus();
        // Row navigation owns the pad again: restore the
        // overlay marker the text sub-state released (see
        // settings_apply_confirm's EnterText arm), so the OSK
        // auto-show stays suppressed for the overlay. Its blur
        // also hides any auto-owned OSK the typing showed.
        crate::overlay_marker::acquire("settings");
    }

    fn request_close(&self) {
        if let Some(close) = &self.close {
            close();
        }
    }

    /// Rebuild the stop list from the content tree (keybinding
    /// rows were added or removed under us) and re-apply the
    /// highlight to whatever stop now sits at the index.
    fn refresh_stops(&mut self) {
        self.stops = collect_stops(&self.content);
        self.nav.set_len(self.stops.len());
        self.apply_highlight();
    }

    fn move_selection(&mut self, down: bool) {
        if down {
            self.nav.move_down();
        } else {
            self.nav.move_up();
        }
        self.apply_highlight();
    }

    fn apply_highlight(&mut self) {
        if let Some(old) = self.highlighted.take() {
            old.remove_css_class("gamepad-nav-highlight");
        }
        if let Some(idx) = self.nav.selected() {
            if let Some(stop) = self.stops.get(idx) {
                stop.widget.add_css_class("gamepad-nav-highlight");
                self.highlighted = Some(stop.widget.clone());
                scroll_widget_into_view(&self.scroll, &self.content, &stop.widget);
            }
        }
    }

    /// The stop Confirm acts on, with its kind. The caller
    /// performs the action AFTER dropping the nav borrow:
    /// acting can re-enter this state (a Remove button's click
    /// handler rebuilds the stop list).
    fn confirm_target(&self) -> Option<(StopKind, gtk4::Widget)> {
        let idx = self.nav.selected()?;
        let stop = self.stops.get(idx)?;
        Some((stop.kind, stop.widget.clone()))
    }

    fn enter_text(&mut self) {
        self.in_text = true;
    }
}

/// The Linkding section's status line for a given field
/// state: configured, or plainly not. Sync is all-or-nothing
/// on the two fields (spawn_sync no-ops when either is
/// blank), so anything short of both is "not configured".
fn linkding_status_text(url: &str, token: &str) -> String {
    if url.trim().is_empty() || token.trim().is_empty() {
        "Not configured — bookmarks are stored locally only. Sync stays off until both the instance URL and the API token are set.".to_string()
    } else {
        "Configured — bookmarks sync with the instance above.".to_string()
    }
}

/// Whether keyboard focus currently sits inside an Entry within
/// the settings overlay (the entry itself or its internal text
/// widget) — the mixed-input case: a touch tap into a field
/// should behave like the text sub-state for motion keys even
/// though Confirm never entered it.
fn focus_inside_entry(full: &GtkBox) -> bool {
    let Some(focused) = full
        .root()
        .and_then(|root| gtk4::prelude::RootExt::focus(&root))
    else {
        return false;
    };
    let mut cur = Some(focused);
    while let Some(w) = cur {
        if w.downcast_ref::<gtk4::Entry>().is_some() {
            return true;
        }
        if w == *full {
            break;
        }
        cur = w.parent();
    }
    false
}

/// Cycle a GtkDropDown's selection by one step (wrapping),
/// the gamepad path's substitute for opening its popover.
///
/// Two generations of programmatic popover opens were tried
/// and both silently failed on the handheld (Dec 29–30, 2026):
/// `widget.activate()` never presented one in this window,
/// and calling `GtkPopover::popup()` on the dropdown's popover
/// child reported visible but never mapped — a 0×6 allocation,
/// in a minimal window and in a faithful replica of this
/// overlay alike. Only a genuine pointer click presents the
/// popover on this GTK/niri stack, and the pad cannot produce
/// one reliably. So the gamepad path never opens it: cycling
/// sets the selection directly, which fires the same
/// selected-item-notify both dropdowns already persist through
/// (config save, plus the live color-scheme apply). A mouse
/// user's click on the dropdown is untouched by any of this —
/// this function is only reached from the gamepad key handler.
fn cycle_dropdown(widget: &gtk4::Widget, forward: bool) {
    let Some(dd) = widget.downcast_ref::<gtk4::DropDown>() else {
        return;
    };
    let Some(model) = dd.model() else {
        return;
    };
    if let Some(next) =
        crate::overlay_nav::cycled_index(dd.selected(), model.n_items(), forward)
    {
        dd.set_selected(next);
    }
}

/// Perform Confirm's dropdown half, and Left/Right's: if the
/// nav's current stop is a dropdown, cycle it in the given
/// direction and report true. Anything else is not ours to
/// consume. The target is read after dropping the nav borrow,
/// like settings_apply_confirm, for the same re-entry reason.
fn settings_cycle_highlighted_dropdown(nav: &Rc<RefCell<SettingsNav>>, forward: bool) -> bool {
    let target = nav.borrow().confirm_target();
    match target {
        Some((StopKind::DropDown, widget)) => {
            cycle_dropdown(&widget, forward);
            true
        }
        _ => false,
    }
}

/// Perform Confirm (RT, or Enter in row navigation) on the
/// nav's current stop: the click equivalent for its kind,
/// decided by overlay_nav::stop_confirm. Acts after dropping
/// the nav borrow — acting can re-enter the nav state (a
/// Remove click rebuilds the stop list).
fn settings_apply_confirm(nav: &Rc<RefCell<SettingsNav>>) {
    let target = nav.borrow().confirm_target();
    if let Some((kind, widget)) = target {
        match crate::overlay_nav::stop_confirm(kind) {
            crate::overlay_nav::StopConfirm::FlipSwitch => {
                if let Some(sw) = widget.downcast_ref::<gtk4::Switch>() {
                    sw.set_active(!sw.is_active());
                }
            }
            crate::overlay_nav::StopConfirm::CycleDropDown => {
                cycle_dropdown(&widget, true);
            }
            crate::overlay_nav::StopConfirm::ActivateButton => {
                widget.activate();
            }
            crate::overlay_nav::StopConfirm::EnterText => {
                // Typing into the field is genuine text input:
                // release the overlay marker BEFORE the entry
                // takes focus, so the OSK auto-show fires for
                // it. exit_text re-acquires the marker.
                crate::overlay_marker::release("settings");
                widget.grab_focus();
                nav.borrow_mut().enter_text();
            }
        }
    }
}

/// Build and attach a full-window settings overlay to the given `Overlay`.
/// Returns a `GtkBox` representing the overlay widget so the caller can
/// track it and remove it later.
///
/// `browser` is the WebKit wrapper when the current tab has one — it is
/// only used to live-apply color-scheme changes. It is deliberately an
/// `Option`: settings used to be gated on having a WebKit tab at all,
/// so on a CEF-backed tab `:settings` silently showed nothing (one
/// eprintln, no UI). With `None`, the overlay still opens and saves;
/// the color scheme then takes effect on the next window.
pub fn show_settings_overlay(
    overlay: &gtk4::Overlay,
    config: Rc<RefCell<Config>>,
    browser: Option<&crate::webkit_browser::WebKitBrowserWrapper>,
) -> SettingsOverlay {
    let full = GtkBox::new(Orientation::Vertical, 0);
    full.add_css_class("command-overlay");
    full.add_css_class("background");
    full.set_halign(Align::Fill);
    full.set_valign(Align::Fill);
    full.set_focusable(true);

    // --- Title ---
    let title = Label::new(Some("Settings"));
    title.add_css_class("title-1");
    title.set_margin_top(24);
    title.set_margin_start(80);
    title.set_margin_end(80);
    title.set_halign(Align::Start);
    full.append(&title);

    // --- Scrollable content ---
    let scroll = ScrolledWindow::builder().vexpand(true).build();
    let content = GtkBox::new(Orientation::Vertical, 12);
    content.set_margin_start(80);
    content.set_margin_end(80);
    content.set_margin_bottom(24);

    // Gamepad navigation state (see SettingsNav). Created before
    // the sections so the keybinding rows' Remove handlers —
    // built by rebuild_binding_rows below — can refresh the stop
    // list when they rebuild the rows. Stops are collected once
    // the content is fully assembled, at the bottom of this fn.
    let nav = Rc::new(RefCell::new(SettingsNav::new(
        full.clone(),
        scroll.clone(),
        content.clone(),
    )));

    // Section: Window Sleep Mode
    let sleep_title = Label::new(Some("Window Sleep Mode"));
    sleep_title.add_css_class("title-2");
    sleep_title.set_halign(Align::Start);
    content.append(&sleep_title);
    
    let sleep_desc = Label::new(Some("Automatically suspend inactive windows after 15 minutes to save memory"));
    sleep_desc.add_css_class("caption");
    sleep_desc.set_halign(Align::Start);
    content.append(&sleep_desc);
    
    let sleep_switch = gtk4::Switch::new();
    sleep_switch.set_active(config.borrow().enable_window_sleep);
    sleep_switch.set_halign(Align::Start);
    sleep_switch.set_margin_top(8);
    
    let config_sleep = config.clone();
    sleep_switch.connect_active_notify(move |switch| {
        let mut cfg = config_sleep.borrow_mut();
        cfg.enable_window_sleep = switch.is_active();
        let _ = cfg.save();
    });
    
    content.append(&sleep_switch);
    
    // Section: Color Scheme
    let color_scheme_title = Label::new(Some("Color Scheme"));
    color_scheme_title.add_css_class("title-2");
    color_scheme_title.set_halign(Align::Start);
    content.append(&color_scheme_title);
    
    let color_scheme_desc = Label::new(Some("Choose how web pages should appear (Light, Dark, or match the system theme)"));
    color_scheme_desc.add_css_class("caption");
    color_scheme_desc.set_halign(Align::Start);
    content.append(&color_scheme_desc);
    
    let color_scheme_row = GtkBox::new(Orientation::Horizontal, 8);
    color_scheme_row.set_margin_top(8);
    
    let color_scheme_list = gtk4::StringList::new(&["Match System", "Light", "Dark"]
    );
    let color_scheme_combo = gtk4::DropDown::new(Some(color_scheme_list.clone()), None::<&gtk4::Expression>);
    color_scheme_combo.set_hexpand(true);
    // Set initial selection from config
    let initial_idx = match config.borrow().color_scheme_mode {
        crate::config::ColorSchemeMode::MatchSystem => 0,
        crate::config::ColorSchemeMode::Light => 1,
        crate::config::ColorSchemeMode::Dark => 2,
    };
    color_scheme_combo.set_selected(initial_idx);
    
    let config_color = config.clone();
    let browser_color = browser.cloned();
    color_scheme_combo.connect_selected_item_notify(move |combo| {
        let mode = match combo.selected() {
            1 => crate::config::ColorSchemeMode::Light,
            2 => crate::config::ColorSchemeMode::Dark,
            _ => crate::config::ColorSchemeMode::MatchSystem,
        };
        {
            let mut cfg = config_color.borrow_mut();
            cfg.color_scheme_mode = mode.clone();
            let _ = cfg.save();
        }
        // Apply immediately to the current browser, when this tab
        // has a WebKit view to apply it to.
        if let Some(browser) = &browser_color {
            let scheme = match mode {
                crate::config::ColorSchemeMode::MatchSystem => {
                    if crate::noctalia::is_dark_preferred() { "dark" } else { "light" }
                }
                crate::config::ColorSchemeMode::Dark => "dark",
                crate::config::ColorSchemeMode::Light => "light",
            };
            browser.set_color_scheme(scheme);
        }
    });
    
    color_scheme_row.append(&color_scheme_combo);
    content.append(&color_scheme_row);
    
    // Section: Home page
    let home_title = Label::new(Some("Home Page"));
    home_title.add_css_class("title-2");
    home_title.set_halign(Align::Start);
    content.append(&home_title);

    let home_row = GtkBox::new(Orientation::Horizontal, 8);
    home_row.set_margin_top(8);

    let home_entry = Entry::new();
    home_entry.set_hexpand(true);
    home_entry.set_placeholder_text(Some("https://example.com"));
    home_entry.set_text(&config.borrow().home_page);

    let save_home_btn = Button::with_label("Save");
    save_home_btn.add_css_class("suggested-action");

    let config_home = config.clone();
    let home_entry_c = home_entry.clone();
    save_home_btn.connect_clicked(move |_btn| {
        let url = home_entry_c.text().to_string().trim().to_string();
        if !url.is_empty() {
            let mut cfg = config_home.borrow_mut();
            cfg.home_page = url;
            let _ = cfg.save();
        }
    });

    home_row.append(&home_entry);
    home_row.append(&save_home_btn);
    content.append(&home_row);

    // Section: Default Search Engine
    let search_title = Label::new(Some("Default Search Engine"));
    search_title.add_css_class("title-2");
    search_title.set_halign(Align::Start);
    content.append(&search_title);

    let search_desc = Label::new(Some("Choose which search engine is used for the :search command"));
    search_desc.add_css_class("caption");
    search_desc.set_halign(Align::Start);
    content.append(&search_desc);

    let engines = &config.borrow().search.engines;
    let engine_names: Vec<String> = engines.iter().map(|e| e.name.clone()).collect();
    let engine_name_strs: Vec<&str> = engine_names.iter().map(|s| s.as_str()).collect();
    let current_default = config.borrow().search.default.clone();

    let search_list = gtk4::StringList::new(&engine_name_strs);
    let search_combo = gtk4::DropDown::new(Some(search_list.clone()), None::<&gtk4::Expression>);
    search_combo.set_hexpand(true);
    search_combo.set_margin_top(8);

    let default_idx = engines.iter().position(|e| e.name.eq_ignore_ascii_case(&current_default)).unwrap_or(0);
    search_combo.set_selected(default_idx as u32);

    let config_search = config.clone();
    search_combo.connect_selected_item_notify(move |combo| {
        let idx = combo.selected() as usize;
        let mut cfg = config_search.borrow_mut();
        if let Some(engine) = cfg.search.engines.get(idx) {
            cfg.search.default = engine.name.clone();
            let _ = cfg.save();
        }
    });

    content.append(&search_combo);

    // Section: Linkding Bookmark Sync
    let ld_title = Label::new(Some("Linkding Bookmark Sync"));
    ld_title.add_css_class("title-2");
    ld_title.set_halign(Align::Start);
    content.append(&ld_title);

    let ld_desc = Label::new(Some("Sync bookmarks with a Linkding instance. Bookmarks sync when both fields are set; clear both for local-only bookmarks."));
    ld_desc.add_css_class("caption");
    ld_desc.set_halign(Align::Start);
    content.append(&ld_desc);

    // The configured state, stated plainly. spawn_sync no-ops
    // silently when either field is blank, and the section
    // used to imply sync was one field away when in fact
    // nothing was configured at all (Dec 29 audit — the Ally
    // had shipped with both fields empty). Say which world we
    // are in; the Save handler keeps this current.
    let ld_status = Label::new(Some(&linkding_status_text(
        &config.borrow().linkding_url,
        &config.borrow().linkding_token,
    )));
    ld_status.add_css_class("caption");
    ld_status.set_halign(Align::Start);
    ld_status.set_margin_top(4);
    content.append(&ld_status);

    let ld_url_row = GtkBox::new(Orientation::Horizontal, 8);
    ld_url_row.set_margin_top(8);

    let ld_url_entry = Entry::new();
    ld_url_entry.set_hexpand(true);
    ld_url_entry.set_placeholder_text(Some("Linkding instance URL (e.g. https://links.akinus21.com)"));
    ld_url_entry.set_text(&config.borrow().linkding_url);
    ld_url_row.append(&ld_url_entry);
    content.append(&ld_url_row);

    let ld_token_row = GtkBox::new(Orientation::Horizontal, 8);
    ld_token_row.set_margin_top(8);

    let ld_token_entry = Entry::new();
    ld_token_entry.set_hexpand(true);
    ld_token_entry.set_placeholder_text(Some("Linkding API token"));
    ld_token_entry.set_text(&config.borrow().linkding_token);
    ld_token_entry.set_visibility(false);
    ld_token_entry.set_icon_from_icon_name(
        gtk4::EntryIconPosition::Secondary,
        Some("view-reveal-symbolic"),
    );
    ld_token_entry.set_icon_tooltip_text(
        gtk4::EntryIconPosition::Secondary,
        Some("Show/hide token"),
    );
    // Track the masked state ourselves: Entry's visibility getter
    // would collide with Widget::is_visible in the prelude.
    let ld_token_shown = Rc::new(Cell::new(false));
    let ld_token_shown_c = ld_token_shown.clone();
    ld_token_entry.connect_icon_press(move |entry, _pos| {
        let shown = !ld_token_shown_c.get();
        ld_token_shown_c.set(shown);
        entry.set_visibility(shown);
    });

    let save_ld_btn = Button::with_label("Save");
    save_ld_btn.add_css_class("suggested-action");

    let config_ld = config.clone();
    let ld_url_entry_c = ld_url_entry.clone();
    let ld_token_entry_c = ld_token_entry.clone();
    let ld_status_c = ld_status.clone();
    save_ld_btn.connect_clicked(move |_btn| {
        let url = ld_url_entry_c.text().to_string().trim().to_string();
        let token = ld_token_entry_c.text().to_string().trim().to_string();
        // Reflect what the fields now say, even if the save
        // below refuses the URL: the status line describes the
        // configuration, not the click.
        ld_status_c.set_text(&linkding_status_text(&url, &token));
        // Home Page idiom: refuse the save and keep the old values
        // when the input is unusable — here, a non-empty URL that
        // is not an absolute http(s) URL with a host.
        if !crate::config::is_valid_linkding_url(&url) {
            return;
        }
        {
            let mut cfg = config_ld.borrow_mut();
            cfg.linkding_url = url.clone();
            cfg.linkding_token = token.clone();
            let _ = cfg.save();
        }
        // Take effect immediately: spawn_sync reads its targets
        // from these arguments and no-ops when either is blank,
        // so a save (or a clear back to local-only) needs no
        // restart.
        crate::linkding::spawn_sync(&url, &token);
    });

    ld_token_row.append(&ld_token_entry);
    ld_token_row.append(&save_ld_btn);
    content.append(&ld_token_row);

    // Section: 1Password Autofill
    let op_title = Label::new(Some("1Password Autofill"));
    op_title.add_css_class("title-2");
    op_title.set_halign(Align::Start);
    content.append(&op_title);

    let op_desc = Label::new(Some("Fill logins from the 1Password CLI with :login, :totp, or Ctrl+backslash. Explicit action only — nothing fills on page load, and Iron stores no vault data. The CLI must be signed in once in a terminal (op signin) or use 1Password desktop app integration."));
    op_desc.add_css_class("caption");
    op_desc.set_halign(Align::Start);
    op_desc.set_wrap(true);
    op_desc.set_xalign(0.0);
    content.append(&op_desc);

    // Availability only: this runs `op --version`, never anything
    // that touches the vault, and off the GTK thread.
    let op_status = Label::new(Some("Checking for the 1Password CLI..."));
    op_status.add_css_class("caption");
    op_status.set_halign(Align::Start);
    op_status.set_wrap(true);
    op_status.set_xalign(0.0);
    content.append(&op_status);
    {
        use crate::autofill::CredentialProvider;
        let binary = config.borrow().onepassword_op_path.clone();
        let label = op_status.clone();
        crate::host::spawn_blocking(
            move || crate::autofill::OnePasswordCli::new(&binary).status(),
            move |text| label.set_text(&text),
        );
    }

    let op_switch = gtk4::Switch::new();
    op_switch.set_active(config.borrow().onepassword_enabled);
    op_switch.set_halign(Align::Start);
    op_switch.set_margin_top(8);
    let config_op = config.clone();
    op_switch.connect_active_notify(move |switch| {
        let mut cfg = config_op.borrow_mut();
        cfg.onepassword_enabled = switch.is_active();
        let _ = cfg.save();
    });
    content.append(&op_switch);

    let op_path_row = GtkBox::new(Orientation::Horizontal, 8);
    op_path_row.set_margin_top(8);
    let op_path_entry = Entry::new();
    op_path_entry.set_hexpand(true);
    op_path_entry.set_placeholder_text(Some("op binary path (blank = op on PATH)"));
    op_path_entry.set_text(&config.borrow().onepassword_op_path);
    let save_op_btn = Button::with_label("Save");
    save_op_btn.add_css_class("suggested-action");
    let config_op_path = config.clone();
    let op_path_entry_c = op_path_entry.clone();
    save_op_btn.connect_clicked(move |_btn| {
        let mut cfg = config_op_path.borrow_mut();
        cfg.onepassword_op_path = op_path_entry_c.text().to_string().trim().to_string();
        let _ = cfg.save();
    });
    op_path_row.append(&op_path_entry);
    op_path_row.append(&save_op_btn);
    content.append(&op_path_row);

    // Section: Gamepad Mode
    let gamepad_title = Label::new(Some("Gamepad Mode"));
    gamepad_title.add_css_class("title-2");
    gamepad_title.set_halign(Align::Start);
    content.append(&gamepad_title);

    let gamepad_desc = Label::new(Some("For the handheld: hints show gamepad button combinations (a, RB, UP…) instead of keyboard letters — press the buttons on the badge to follow that link, exactly like typing hint letters. Leave off on a desktop with a keyboard."));
    gamepad_desc.add_css_class("caption");
    gamepad_desc.set_halign(Align::Start);
    gamepad_desc.set_wrap(true);
    gamepad_desc.set_xalign(0.0);
    content.append(&gamepad_desc);

    let gamepad_switch = gtk4::Switch::new();
    gamepad_switch.set_active(config.borrow().gamepad_mode);
    gamepad_switch.set_halign(Align::Start);
    gamepad_switch.set_margin_top(8);

    let config_gamepad = config.clone();
    gamepad_switch.connect_active_notify(move |switch| {
        let mut cfg = config_gamepad.borrow_mut();
        cfg.gamepad_mode = switch.is_active();
        let _ = cfg.save();
    });

    content.append(&gamepad_switch);

    // Section: Current keybindings
    let kb_title = Label::new(Some("Key Bindings"));
    kb_title.add_css_class("title-2");
    kb_title.set_halign(Align::Start);
    content.append(&kb_title);

    let list = ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::None);
    list.add_css_class("boxed-list");
    let config_list = config.clone();
    rebuild_binding_rows(&list, &config_list.borrow().normal.bindings, config.clone(), overlay, nav.clone());
    content.append(&list);

    // Add-new row
    let add_box = GtkBox::new(Orientation::Horizontal, 6);
    add_box.set_margin_top(8);

    let key_entry = Entry::new();
    key_entry.set_placeholder_text(Some("Key (e.g. f, colon, g)"));
    key_entry.set_hexpand(true);

    let mod_entry = Entry::new();
    mod_entry.set_placeholder_text(Some("Modifiers (e.g. shift ctrl)"));
    mod_entry.set_hexpand(true);

    let act_entry = Entry::new();
    act_entry.set_placeholder_text(Some("Action (e.g. hint, command)"));
    act_entry.set_hexpand(true);

    let add_btn = Button::with_label("Add Binding");
    add_btn.add_css_class("suggested-action");

    add_box.append(&key_entry);
    add_box.append(&mod_entry);
    add_box.append(&act_entry);
    add_box.append(&add_btn);
    content.append(&add_box);

    let list_weak = list.downgrade();
    let config_weak = config.clone();
    let overlay_weak = overlay.downgrade();
    let nav_add = nav.clone();
    add_btn.connect_clicked(move |_btn| {
        let key = key_entry.text().to_string().trim().to_lowercase();
        let mods: Vec<String> = mod_entry
            .text()
            .to_string()
            .split_whitespace()
            .map(|s| s.to_lowercase().to_string())
            .collect();
        let action = act_entry.text().to_string().trim().to_lowercase();

        if key.is_empty() || action.is_empty() {
            return;
        }

        {
            let mut cfg = config_weak.borrow_mut();
            cfg.normal.bindings.push(KeyBinding {
                key,
                modifier: mods,
                action,
            });
            let _ = cfg.save();
        }

        if let Some(list) = list_weak.upgrade() {
            rebuild_binding_rows(
                &list,
                &config_weak.borrow().normal.bindings,
                config_weak.clone(),
                &overlay_weak.upgrade().unwrap(),
                nav_add.clone(),
            );
            // The rows (and their Remove buttons) are new
            // widgets; the nav stop list must be re-collected.
            nav_add.borrow_mut().refresh_stops();
        }

        key_entry.set_text("");
        mod_entry.set_text("");
        act_entry.set_text("");
    });

    scroll.set_child(Some(&content));
    full.append(&scroll);

    // --- Bottom escape hint ---
    let esc_hint = Label::new(Some(if config.borrow().gamepad_mode_enabled() {
        "RT/Enter confirm · ←/→ adjust dropdown · B/Esc back · View dismisses the keyboard"
    } else {
        "Press Escape to close settings"
    }));
    esc_hint.add_css_class("caption");
    esc_hint.add_css_class("command-help");
    esc_hint.set_margin_bottom(4);
    full.append(&esc_hint);

    let iron_version = env!("CARGO_PKG_VERSION");
    let version_label = Label::new(Some(&format!("Iron {}", iron_version)));
    version_label.add_css_class("caption");
    version_label.add_css_class("command-help");
    version_label.set_margin_bottom(12);
    full.append(&version_label);

    // --- Gamepad navigation ---
    // Collect the stop list now that the content is assembled,
    // and wire the overlay's key handling. The controller is
    // capture-phase on the overlay root so it sees keys ahead of
    // the focused stop (the same pattern as the window handler).
    // Escape is deliberately NOT handled here: the window-level
    // handler owns it, consulting this nav state first (see
    // build_window's Escape branch). With gamepad mode off, every
    // key passes through and the overlay is exactly what it was.
    nav.borrow_mut().refresh_stops();
    let key_ctl = EventControllerKey::new();
    key_ctl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    full.add_controller(key_ctl.clone());
    let ctl_config = config.clone();
    let ctl_nav = nav.clone();
    let ctl_full = full.clone();
    key_ctl.connect_key_pressed(move |_, keyval, _, modifier| {
        if !ctl_config.borrow().gamepad_mode_enabled() {
            return glib::Propagation::Proceed;
        }
        // A dropdown popover owns the keyboard while it is open:
        // the focused widget sits inside it, and GTK's own
        // handling (arrows, Enter, Escape-to-close, after which
        // row navigation resumes) must run unimpeded.
        let focused_in_popover = ctl_full
            .root()
            .and_then(|root| gtk4::prelude::RootExt::focus(&root))
            .map(|w| crate::widget_in_popover(&w))
            .unwrap_or(false);
        if focused_in_popover {
            return glib::Propagation::Proceed;
        }
        match keyval {
            // The pad's vertical inputs in the Iron layer: arrow
            // keys (a physical keyboard), the left stick (Home /
            // End), and the D-pad (PageUp / PageDown). Motion
            // only moves the highlight; it never changes a value.
            gdk::Key::Up | gdk::Key::Down | gdk::Key::Home | gdk::Key::End
            | gdk::Key::Page_Up | gdk::Key::Page_Down => {
                // In the text sub-state (or a field focused by
                // touch), the entry owns its cursor keys.
                if ctl_nav.borrow().in_text() || focus_inside_entry(&ctl_full) {
                    return glib::Propagation::Proceed;
                }
                let down = matches!(
                    keyval,
                    gdk::Key::Down | gdk::Key::End | gdk::Key::Page_Down
                );
                ctl_nav.borrow_mut().move_selection(down);
                glib::Propagation::Stop
            }
            // The pad's horizontal inputs: Left/Right arrows,
            // and the left stick's Ctrl+Tab / Ctrl+Shift+Tab
            // pair. On a dropdown stop they adjust its value —
            // backward and forward — since the gamepad path
            // never opens the popover (see cycle_dropdown).
            // On any other stop they are not ours: entries keep
            // their cursor keys, and elsewhere the keys fall
            // through exactly as before. In the text sub-state
            // (or a field focused by touch) they are the
            // entry's, unconditionally.
            gdk::Key::Left | gdk::Key::Right => {
                if ctl_nav.borrow().in_text() || focus_inside_entry(&ctl_full) {
                    return glib::Propagation::Proceed;
                }
                let forward = keyval == gdk::Key::Right;
                if settings_cycle_highlighted_dropdown(&ctl_nav, forward) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab
                if modifier.contains(gdk::ModifierType::CONTROL_MASK) =>
            {
                if ctl_nav.borrow().in_text() || focus_inside_entry(&ctl_full) {
                    return glib::Propagation::Proceed;
                }
                let forward = keyval == gdk::Key::Tab;
                if settings_cycle_highlighted_dropdown(&ctl_nav, forward) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            _ if crate::is_ctrl_i(keyval, modifier) => {
                // RT: Confirm. In the text sub-state it is the
                // exit back to row navigation — and ONLY there.
                // A field can hold GTK focus without the
                // sub-state (it keeps focus after exit_text, or
                // was clicked directly), and routing those
                // presses to exit_text swallowed the first
                // confirm after editing a field (device proof,
                // Dec 30, 2026: the first RT on a switch after
                // leaving a field did nothing). The
                // focus_inside_entry disjunct stays on the
                // motion and Return arms, where falling through
                // to the entry is correct; here it would eat
                // the confirm.
                if ctl_nav.borrow().in_text() {
                    ctl_nav.borrow_mut().exit_text();
                    return glib::Propagation::Stop;
                }
                settings_apply_confirm(&ctl_nav);
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter => {
                // A on the pad is Enter in the Iron layer:
                // Confirm too, in row navigation. (Before this,
                // Enter did nothing at all in the overlay —
                // half of the Dec 29 audit's "dropdowns don't
                // open" report: the A press was simply unrouted.)
                // In the text sub-state Enter belongs to the
                // entry, as do the keys of a field focused
                // directly (touch): fall through untouched.
                if ctl_nav.borrow().in_text() || focus_inside_entry(&ctl_full) {
                    return glib::Propagation::Proceed;
                }
                settings_apply_confirm(&ctl_nav);
                glib::Propagation::Stop
            }
            gdk::Key::slash => {
                // B in the Iron layer. Inside a text field a
                // slash is text (URLs need them) and falls
                // through; in row navigation it is Back, which
                // for this single-column overlay means close —
                // through the caller's callback, which owns the
                // overlay bookkeeping.
                if ctl_nav.borrow().in_text() || focus_inside_entry(&ctl_full) {
                    glib::Propagation::Proceed
                } else {
                    ctl_nav.borrow().request_close();
                    glib::Propagation::Stop
                }
            }
            _ => glib::Propagation::Proceed,
        }
    });

    overlay.add_overlay(&full);
    // The overlay owns the pad while it is up: mark it before
    // the caller grabs focus, so the entry focus it may take
    // does not auto-show the OSK over it (overlay_marker).
    crate::overlay_marker::acquire("settings");
    SettingsOverlay { root: full, nav }
}

fn rebuild_binding_rows(
    list: &ListBox,
    bindings: &[KeyBinding],
    config: Rc<RefCell<Config>>,
    overlay: &gtk4::Overlay,
    nav: Rc<RefCell<SettingsNav>>,
) {
    while let Some(row) = list.first_child() {
        list.remove(&row);
    }

    for (idx, binding) in bindings.iter().enumerate() {
        let row = ListBoxRow::new();
        let hbox = GtkBox::new(Orientation::Horizontal, 12);
        hbox.set_margin_top(6);
        hbox.set_margin_bottom(6);
        hbox.set_margin_start(12);
        hbox.set_margin_end(12);

        let mod_str = if binding.modifier.is_empty() {
            "—".to_string()
        } else {
            binding.modifier.join(" ").to_uppercase()
        };

        let label = Label::new(Some(&format!(
            "{}  │  {}  →  {}",
            mod_str, binding.key, binding.action
        )));
        label.set_hexpand(true);
        label.set_halign(Align::Start);
        hbox.append(&label);

        let protected = PROTECTED_ACTIONS.contains(&binding.action.as_str());

        if !protected {
            let del_btn = Button::with_label("Remove");
            del_btn.add_css_class("destructive-action");
            let config_c = config.clone();
            let list_weak = list.downgrade();
            let overlay_ref = overlay.clone();
            let nav_c = nav.clone();
            del_btn.connect_clicked(move |_btn| {
                {
                    let mut cfg = config_c.borrow_mut();
                    if idx < cfg.normal.bindings.len() {
                        cfg.normal.bindings.remove(idx);
                        let _ = cfg.save();
                    }
                }
                if let Some(list) = list_weak.upgrade() {
                    rebuild_binding_rows(
                        &list,
                        &config_c.borrow().normal.bindings,
                        config_c.clone(),
                        &overlay_ref,
                        nav_c.clone(),
                    );
                    // The rows (and their Remove buttons) are
                    // new widgets; re-collect the nav stops.
                    nav_c.borrow_mut().refresh_stops();
                }
            });
            hbox.append(&del_btn);
        } else {
            let tag = Label::new(Some("protected"));
            tag.add_css_class("caption");
            tag.set_opacity(0.5);
            hbox.append(&tag);
        }

        row.set_child(Some(&hbox));
        list.append(&row);
    }
}
