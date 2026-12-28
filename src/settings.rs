use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::ListModel;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Entry, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow};

use crate::config::{Config, KeyBinding};

const PROTECTED_ACTIONS: [&str; 2] = ["hint", "command"];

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
) -> GtkBox {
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
    save_ld_btn.connect_clicked(move |_btn| {
        let url = ld_url_entry_c.text().to_string().trim().to_string();
        let token = ld_token_entry_c.text().to_string().trim().to_string();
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
    rebuild_binding_rows(&list, &config_list.borrow().normal.bindings, config.clone(), overlay);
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
            );
        }

        key_entry.set_text("");
        mod_entry.set_text("");
        act_entry.set_text("");
    });

    scroll.set_child(Some(&content));
    full.append(&scroll);

    // --- Bottom escape hint ---
    let esc_hint = Label::new(Some("Press Escape to close settings"));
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

    overlay.add_overlay(&full);
    full
}

fn rebuild_binding_rows(
    list: &ListBox,
    bindings: &[KeyBinding],
    config: Rc<RefCell<Config>>,
    overlay: &gtk4::Overlay,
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
                    );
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
