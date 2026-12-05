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
//! typing into a field works exactly as expected. It's entered by:
//! - Ctrl+i: focuses the first eligible input field on the page and
//!   enters insert mode in one step (see FOCUS_FIRST_INPUT_SCRIPT) —
//!   the primary, self-sufficient entry point; doesn't depend on any
//!   click ever happening.
//! - a genuine (`isTrusted`) click on an editable element, detected
//!   via BRIDGE_SCRIPT — never by a page calling `.focus()`
//!   programmatically on its own (isTrusted is false for that).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use crate::engine::Browser;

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

    /// Enters insert mode and focuses the first eligible input field
    /// on the page, so Ctrl+i alone is enough to start typing — no
    /// Tab-hunting for the right field, and no dependency on the
    /// click-detection bridge ever having fired.
    pub fn activate_and_focus_first(&self, browser: &Browser) {
        self.set(true);
        browser.execute_js(Self::FOCUS_FIRST_INPUT_SCRIPT);
    }

    /// Enters insert mode without focusing anything — used when a
    /// field is already focused (e.g. the click-detection bridge
    /// already fired) and we just need to flip the mode flag.
    pub fn activate(&self) {
        self.set(true);
    }

    /// Exits insert mode and blurs whatever the page currently has
    /// focused, so a stray Tab/click-triggered focus doesn't
    /// re-capture keys immediately after Escape.
    pub fn deactivate(&self, browser: &Browser) {
        self.set(false);
        browser.execute_js(
            "if (document.activeElement && document.activeElement.blur) { document.activeElement.blur(); }",
        );
    }

    /// Moves focus to the next eligible input field, cycling back to
    /// the first once the end of the list is reached. Called when
    /// the "insert" binding (Ctrl+i by default) is pressed again
    /// while insert mode is already active, so repeated presses walk
    /// through every writable field on the page — deliberately NOT
    /// bound to Tab, since Tab must still behave like a normal
    /// browser Tab (visiting links/buttons too) whenever the page,
    /// not Iron, is driving focus.
    pub fn focus_next(&self, browser: &Browser) {
        browser.execute_js(Self::FOCUS_NEXT_INPUT_SCRIPT);
    }

    /// JS run on demand (via activate_and_focus_first) to find the
    /// first visible, enabled, editable element in DOM order and
    /// focus it. Shares the same editability definition as
    /// BRIDGE_SCRIPT below, intentionally kept separate/duplicated
    /// rather than factored into one shared helper, since these two
    /// scripts are injected at different times (this one on-demand,
    /// BRIDGE_SCRIPT once per page load) and keeping them independent
    /// avoids ordering dependencies between the two injections.
    pub const FOCUS_FIRST_INPUT_SCRIPT: &'static str = r#"
(function() {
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
    function isVisible(el) {
        const style = window.getComputedStyle(el);
        if (style.display === 'none' || style.visibility === 'hidden') return false;
        if (el.offsetWidth === 0 && el.offsetHeight === 0) return false;
        return true;
    }
    const candidates = document.querySelectorAll(
        'input, textarea, select, [contenteditable="true"], [contenteditable=""]'
    );
    let focused = false;
    for (const el of candidates) {
        if (el.disabled || el.readOnly) continue;
        if (!isEditable(el)) continue;
        if (!isVisible(el)) continue;
        el.focus();
        focused = true;
        break;
    }
    if (!focused) {
        // No eligible field on this page. Rust entered insert mode
        // optimistically when it ran this script; without this
        // report-back the user would be trapped in insert mode
        // (badge showing, Iron's bindings dead, keystrokes going
        // nowhere) until they thought to press Escape. Cancel the
        // mode instead — Ctrl+i on a field-less page is a no-op.
        if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_input_mode) {
            window.webkit.messageHandlers.iron_input_mode.postMessage('exit');
        }
    }
})();
"#;

    /// JS run on demand (via focus_next) to advance focus from
    /// whichever candidate is currently focused (if any) to the next
    /// one in DOM order, wrapping around to the first when the
    /// currently-focused element is the last candidate or isn't a
    /// candidate at all (e.g. focus got knocked off the field
    /// somehow) — same eligibility rules as FOCUS_FIRST_INPUT_SCRIPT.
    pub const FOCUS_NEXT_INPUT_SCRIPT: &'static str = r#"
(function() {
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
    function isVisible(el) {
        const style = window.getComputedStyle(el);
        if (style.display === 'none' || style.visibility === 'hidden') return false;
        if (el.offsetWidth === 0 && el.offsetHeight === 0) return false;
        return true;
    }
    const candidates = Array.from(document.querySelectorAll(
        'input, textarea, select, [contenteditable="true"], [contenteditable=""]'
    )).filter(function(el) {
        return !el.disabled && !el.readOnly && isEditable(el) && isVisible(el);
    });
    if (candidates.length === 0) {
        // The fields this keypress was cycling through are gone
        // (page changed under us) — leave insert mode rather than
        // leaving the user in a mode with nothing to type into.
        if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_input_mode) {
            window.webkit.messageHandlers.iron_input_mode.postMessage('exit');
        }
        return;
    }
    const current = document.activeElement;
    const idx = candidates.indexOf(current);
    const next = candidates[(idx + 1) % candidates.length];
    next.focus();
    if (next.select && next.tagName === 'INPUT') { /* leave text as-is, just focus */ }
})();
"#;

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

    function post(msg) {
        if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_input_mode) {
            window.webkit.messageHandlers.iron_input_mode.postMessage(msg);
        }
    }

    document.addEventListener('focusin', function(e) {
        if (!e.isTrusted) return;
        if (isEditable(e.target)) {
            post('enter');
        }
    }, true);

    document.addEventListener('focusout', function(e) {
        if (!e.isTrusted) return;
        if (!isEditable(e.target)) return;
        // Focus moving directly to another editable element (the
        // user clicked the next field, or the page auto-advances
        // focus, e.g. segmented OTP inputs) is NOT an exit — the
        // matching focusin will post 'enter' anyway, and posting
        // 'exit' first used to flip Rust to normal mode for the gap
        // between the two messages, eating or mis-routing any
        // keystroke that landed in between.
        if (e.relatedTarget && isEditable(e.relatedTarget)) return;
        // Otherwise defer the decision one tick and look at where
        // focus actually settled: some pages move focus with a
        // script in the same turn (relatedTarget null at focusout
        // time, editable element focused by the time we check).
        // Only report a real exit when nothing editable holds focus.
        setTimeout(function() {
            if (!isEditable(document.activeElement)) {
                post('exit');
            }
        }, 0);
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
