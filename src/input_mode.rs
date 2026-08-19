//! Vim-like input/normal mode.
//!
//! By default ("normal mode"), Iron's own keybindings own every
//! keystroke — pages cannot silently steal keyboard focus by calling
//! `.focus()` on an input element (a common pattern on e.g. search
//! homepages), because the window's key controller runs in the
//! GTK4 *capture* phase and intercepts keys before they're ever
//! dispatched down to the focused WebView/DOM element.
//!
//! "Insert mode" is the escape hatch: while active, keypresses (other
//! than Escape) are allowed to fall through to the page as normal, so
//! typing into a field works exactly as expected. It's entered only
//! by a deliberate user action — the `i` binding, or a genuine
//! (`isTrusted`) click on an editable element — never by a page
//! calling `.focus()` programmatically on its own.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use crate::webkit_browser::WebKitBrowserWrapper;

type ChangeListener = Box<dyn Fn(bool)>;

#[derive(Clone)]
pub struct InputMode {
    active: Rc<Cell<bool>>,
    // A single listener slot is enough here — only the mode-indicator
    // UI in main.rs needs to observe this — so this stays simple
    // rather than building out a general multi-listener registry.
    listener: Rc<RefCell<Option<ChangeListener>>>,
}

impl InputMode {
    pub fn new() -> Self {
        InputMode {
            active: Rc::new(Cell::new(false)),
            listener: Rc::new(RefCell::new(None)),
        }
    }

    /// Registers a callback fired with the new state whenever insert
    /// mode is entered or exited (from any of activate() / deactivate()
    /// / handle_bridge_message()).
    pub fn on_change<F: Fn(bool) + 'static>(&self, f: F) {
        *self.listener.borrow_mut() = Some(Box::new(f));
    }

    fn set(&self, value: bool) {
        if self.active.get() != value {
            self.active.set(value);
            if let Some(f) = self.listener.borrow().as_ref() {
                f(value);
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.get()
    }

    /// Enters insert mode. Does not itself focus anything — for the
    /// explicit `i` binding, the user is expected to already be
    /// looking at (or about to click) the field they want to type
    /// into. Auto-entry from a real click is handled separately via
    /// `handle_bridge_message`.
    pub fn activate(&self) {
        self.set(true);
    }

    /// Exits insert mode and blurs whatever the page currently has
    /// focused, so a stray Tab/click-triggered focus doesn't
    /// re-capture keys immediately after Escape.
    pub fn deactivate(&self, browser: &WebKitBrowserWrapper) {
        self.set(false);
        browser.execute_js(
            "if (document.activeElement && document.activeElement.blur) { document.activeElement.blur(); }",
        );
    }

    /// JS installed on every page load to detect *genuine* user
    /// clicks (event.isTrusted) landing on an editable element, and
    /// report them back via the "iron_input_mode" script message
    /// handler. Programmatic focus (e.g. a page's own auto-focus JS
    /// running on load) is not user-trusted and is deliberately
    /// ignored here — that's the whole point of this feature.
    pub const BRIDGE_SCRIPT: &'static str = r#"
(function() {
    if (window.__iron_input_mode_installed) return;
    window.__iron_input_mode_installed = true;

    function isEditable(el) {
        if (!el) return false;
        if (el.isContentEditable) return true;
        const tag = el.tagName;
        if (tag === 'TEXTAREA') return true;
        if (tag === 'SELECT') return true;
        if (tag === 'INPUT') {
            const t = (el.type || 'text').toLowerCase();
            return !['button', 'submit', 'reset', 'checkbox', 'radio', 'file', 'image', 'range', 'color'].includes(t);
        }
        return false;
    }

    document.addEventListener('focusin', function(e) {
        if (!e.isTrusted) return;
        if (isEditable(e.target)) {
            if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_input_mode) {
                window.webkit.messageHandlers.iron_input_mode.postMessage('enter');
            }
        }
    }, true);

    document.addEventListener('focusout', function(e) {
        if (!e.isTrusted) return;
        if (isEditable(e.target)) {
            if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_input_mode) {
                window.webkit.messageHandlers.iron_input_mode.postMessage('exit');
            }
        }
    }, true);
})();
"#;

    /// Called from the script-message-received handler with the raw
    /// message body ("enter" / "exit").
    pub fn handle_bridge_message(&self, message: &str) {
        match message {
            "enter" => self.set(true),
            "exit" => self.set(false),
            _ => {}
        }
    }
}
