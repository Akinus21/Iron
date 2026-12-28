use crate::engine::Browser;

/// JavaScript module for hint overlays — injected on activate, self-contained.
/// Supports:
/// - hint generation, filtering, and auto-click on single visible match
/// - selection tracking (arrow keys)   
/// - commit-on-Enter (click currently selected / exact matching / last visible)
const HINT_JS_MODULE: &str = r#"
(function() {
  const CHARS = "asdfjklghqwer";
  let _hints = [];
  let _selection = -1;
  // Gamepad mode (docs/gamepad-mode.md): set by Rust after this
  // module is injected and before __iron_hints_activate() runs.
  // Guarded so re-injection on the same page doesn't reset a flag
  // Rust already set; Rust sets it explicitly on every activation
  // either way.
  if (window.__iron_hints_gamepad === undefined) {
    window.__iron_hints_gamepad = false;
  }

  function labels(count) {
    const out = [];
    for (const c of CHARS) { out.push(c); if (out.length >= count) return out; }
    for (const c1 of CHARS) {
      for (const c2 of CHARS) {
        out.push(c1 + c2);
        if (out.length >= count) return out;
      }
    }
    return out;
  }

  window.__iron_hints_activate = function() {
    const gp = window.__iron_hints_gamepad;
    window.__iron_hints_deactivate();
    // Install a focus-capture listener that blurs anything trying to steal focus,
    // but exempts text input fields so they can receive focus after a hint commit.
    window.__iron_hint_focus_trap = function(e) {
      const tag = e.target && e.target.tagName ? e.target.tagName.toLowerCase() : '';
      const type = e.target && e.target.type ? e.target.type.toLowerCase() : '';
      if (tag === 'input' && (type === 'text' || type === 'password' || type === 'email' || type === 'search' || type === 'number' || type === 'tel' || type === 'url' || type === 'textarea')) return;
      if (tag === 'textarea') return;
      if (e.target && e.target !== document.body) {
        e.target.blur();
        e.stopImmediatePropagation();
      }
    };
    document.addEventListener('focus', window.__iron_hint_focus_trap, true);
    if (document.activeElement) { document.activeElement.blur(); }
    const els = document.querySelectorAll(
      'a[href], button, input:not([type="hidden"]), textarea, [role="button"], [onclick], summary, [tabindex]',
    );
    const lbls = labels(els.length);
    _hints = [];
    _selection = -1;
    let i = 0;
    for (const el of els) {
      if (i >= lbls.length) break;
      if (el.offsetParent === null) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      if (rect.top < 0 || rect.left < 0 || rect.top > window.innerHeight || rect.left > window.innerWidth) continue;
      const label = lbls[i++];
      const div = document.createElement('div');
      div.className = '__iron_hint';
      // Gamepad badges show the hint's 1-based position among the
      // visible set, never its keyboard label: the number tells the
      // user where they are in the stepping order, and nothing in
      // gamepad mode is ever typed. _hints.length is the pre-push
      // count, so +1 is this hint's ordinal.
      div.textContent = gp ? String(_hints.length + 1) : label;
      div.style.cssText = [
        'position:fixed',
        'z-index:2147483647',
        'pointer-events:none',
        'left:' + Math.max(0, rect.left) + 'px',
        'top:' + Math.max(0, rect.top) + 'px',
      ].concat(gp ? [
        // Purple Haze, sized to read at couch distance.
        'background:#0C070D',
        'color:#A8E000',
        'font:bold 14px monospace',
        'padding:2px 7px',
        'border:2px solid #6B3FA0',
        'border-radius:4px',
        'box-shadow:0 2px 6px rgba(0,0,0,.5)',
      ] : [
        'background:#ffdd57',
        'color:#111',
        'font:bold 11px monospace',
        'padding:1px 4px',
        'border-radius:3px',
        'box-shadow:0 1px 3px rgba(0,0,0,.4)',
      ]).join(';');
      // Track each hint's raw label, element, and DOM node
      _hints.push({ el: el, label: label, div: div, visible: true });
      document.body.appendChild(div);
    }
    // Gamepad mode always has a selection: stepping starts from
    // the first hint, so Enter is meaningful from the first moment
    // and the user never faces a wall of badges with none lit.
    if (gp && _hints.length > 0) {
      _hints[0].selected = true;
    }
    __iron_hints_update_selection();
  };

  // Gamepad mode: Rust owns the selection index (hints::HintNav)
  // and asks for the visible count once, right after activation.
  window.__iron_hints_visible_count = function() {
    return _hints.filter(function(h) { return h.visible; }).length;
  };

  // Gamepad mode: select the i-th visible hint absolutely (the
  // index wraps, so a stale count from Rust can never select
  // nothing or throw).
  window.__iron_hints_select_index = function(i) {
    const vis = _hints.filter(function(h) { return h.visible; });
    if (vis.length === 0) return;
    const idx = ((i % vis.length) + vis.length) % vis.length;
    for (const h of _hints) { h.selected = false; }
    vis[idx].selected = true;
    __iron_hints_update_selection();
  };

  // Tell Rust the hint session ended on the JS side (a click went
  // through). Without this, HintManager.active stayed true after an
  // auto-click and the window key handler kept routing keystrokes
  // into a hint mode whose hints no longer existed — the typing just
  // vanished. Guarded like the input-mode bridge: harmless when the
  // handler isn't registered.
  window.__iron_hints_notify_done = function() {
    if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.iron_hints) {
      window.webkit.messageHandlers.iron_hints.postMessage('done');
    }
  };

  window.__iron_hints_filter = function(prefix) {
    let visible = 0;
    let last = null;
    for (const h of _hints) {
      if (h.label.startsWith(prefix)) {
        h.div.style.display = '';
        h.visible = true;
        visible++;
        last = h;
      } else {
        h.div.style.display = 'none';
        h.visible = false;
      }
    }
    // Reset selection to first visible on any prefix change
    _selection = -1;
    __iron_hints_update_selection();
    if (visible === 1 && last) {
      last.el.click();
      window.__iron_hints_deactivate();
      window.__iron_hints_notify_done();
    }
  };

  window.__iron_hints_select_next = function() {
    const vis = _hints.filter(function(h) { return h.visible; });
    if (vis.length === 0) return;
    // find current selected index among visible
    let idx = -1;
    for (let i = 0; i < vis.length; i++) { if (vis[i].selected) { idx = i; break; } }
    const nextIdx = (idx + 1) % vis.length;
    // clear all
    for (const h of _hints) { h.selected = false; }
    vis[nextIdx].selected = true;
    __iron_hints_update_selection();
  };

  window.__iron_hints_select_prev = function() {
    const vis = _hints.filter(function(h) { return h.visible; });
    if (vis.length === 0) return;
    let idx = -1;
    for (let i = 0; i < vis.length; i++) { if (vis[i].selected) { idx = i; break; } }
    let prevIdx = idx - 1;
    if (prevIdx < 0) prevIdx = vis.length - 1;
    for (const h of _hints) { h.selected = false; }
    vis[prevIdx].selected = true;
    __iron_hints_update_selection();
  };

  window.__iron_hints_commit = function() {
    // 1. Exact label match (commit typed prefix as exact label)
    const exact_match = _hints.filter(function(h) { return h.visible && h.label === window.__iron_hints_typed; })[0];
    if (exact_match) { exact_match.el.click(); window.__iron_hints_deactivate(); window.__iron_hints_notify_done(); return; }
    // 2. Currently selected hint
    const selected = _hints.filter(function(h) { return h.visible && h.selected; })[0];
    if (selected) { selected.el.click(); window.__iron_hints_deactivate(); window.__iron_hints_notify_done(); return; }
    // 3. Last remaining visible hint
    const vis = _hints.filter(function(h) { return h.visible; });
    if (vis.length === 1) { vis[0].el.click(); window.__iron_hints_deactivate(); window.__iron_hints_notify_done(); return; }
    // Nothing to commit — just clear the overlays so the user isn't trapped
    window.__iron_hints_deactivate();
    window.__iron_hints_notify_done();
  };

  window.__iron_hints_update_selection = function() {
    const vis = _hints.filter(function(h) { return h.visible; });
    if (window.__iron_hints_gamepad) {
      // Gamepad selection must be unmistakable at distance: the
      // badge inverts to lime and grows, and the *target element*
      // gets a lime outline, so the user sees which link will be
      // followed, not just which badge is lit. Direct property
      // sets (not the cssText string surgery below) because the
      // gamepad badge colours aren't the ones that path rewrites.
      for (const h of vis) {
        if (h.selected) {
          h.div.style.background = '#A8E000';
          h.div.style.color = '#0C070D';
          h.div.style.borderColor = '#A8E000';
          h.div.style.transform = 'scale(1.35)';
          h.el.style.outline = '3px solid #A8E000';
          h.el.style.outlineOffset = '2px';
        } else {
          h.div.style.background = '#0C070D';
          h.div.style.color = '#A8E000';
          h.div.style.borderColor = '#6B3FA0';
          h.div.style.transform = '';
          h.el.style.outline = '';
          h.el.style.outlineOffset = '';
        }
      }
      return;
    }
    for (let i = 0; i < vis.length; i++) {
      const h = vis[i];
      if (h.selected) {
        h.div.style.cssText = h.div.style.cssText.replace(/background:#ffdd57/, 'background:#e08030');
        h.div.style.cssText = h.div.style.cssText.replace(/color:#111/, 'color:#fff');
      } else {
        h.div.style.cssText = h.div.style.cssText.replace(/background:#e08030/, 'background:#ffdd57');
        h.div.style.cssText = h.div.style.cssText.replace(/color:#fff/, 'color:#111');
      }
    }
  };

  window.__iron_hints_deactivate = function() {
    if (window.__iron_hint_focus_trap) {
      document.removeEventListener('focus', window.__iron_hint_focus_trap, true);
      window.__iron_hint_focus_trap = null;
    }
    for (const h of _hints) {
      h.div.remove();
      // Clear any gamepad target outline (never set outside
      // gamepad mode, so clearing unconditionally is safe).
      h.el.style.outline = '';
      h.el.style.outlineOffset = '';
    }
    _hints = [];
    _selection = -1;
  };

  window.__iron_hints_typed = '';
})();
"#;

/// Characters hint labels are built from — must match `CHARS` in
/// HINT_JS_MODULE above. Keys outside this set can never match a
/// label; feeding them to the filter used to poison the typed prefix
/// (filtering the hint set to zero with no way forward but
/// Backspace), so they are ignored instead.
pub const HINT_CHARS: &str = "asdfjklghqwer";

/// Selection state for gamepad hint mode (docs/gamepad-mode.md).
///
/// Rust owns the selection in gamepad mode — the page only renders
/// what it is told (`__iron_hints_select_index`) and reports its
/// visible hint count once, right after activation
/// (`note_hint_count`). Keeping the index arithmetic here makes
/// cycling order and wrap-around unit-testable with the rest of
/// Iron's mode logic instead of only in injected JS.
#[derive(Debug, Default)]
pub struct HintNav {
    count: usize,
    selected: Option<usize>,
}

impl HintNav {
    pub fn new() -> Self {
        HintNav::default()
    }

    /// Forget count and selection (new activation, or mode exit).
    pub fn reset(&mut self) {
        self.count = 0;
        self.selected = None;
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Record the page's visible hint count. A selection the new
    /// count invalidates (the page changed under an active
    /// session) is clamped rather than left pointing past the end.
    pub fn set_count(&mut self, count: usize) {
        self.count = count;
        if let Some(s) = self.selected {
            if count == 0 {
                self.selected = None;
            } else if s >= count {
                self.selected = Some(count - 1);
            }
        }
    }

    /// Select the first hint. Called at gamepad activation to
    /// mirror the page-side auto-selection before the count has
    /// been reported; the page's select_index no-ops when there is
    /// nothing to select, so assuming index 0 exists is safe.
    pub fn select_first(&mut self) -> Option<usize> {
        self.selected = Some(0);
        self.selected
    }

    /// Advance the selection, wrapping from the last hint to the
    /// first. Returns the new index, or the current selection
    /// unchanged when the count is not known yet (the caller then
    /// falls back to the page-side stepping).
    pub fn next(&mut self) -> Option<usize> {
        if self.count == 0 {
            return self.selected;
        }
        let idx = match self.selected {
            Some(s) => (s + 1) % self.count,
            None => 0,
        };
        self.selected = Some(idx);
        Some(idx)
    }

    /// Retard the selection, wrapping from the first hint to the
    /// last. Same unknown-count contract as `next`.
    pub fn prev(&mut self) -> Option<usize> {
        if self.count == 0 {
            return self.selected;
        }
        let idx = match self.selected {
            Some(s) => (s + self.count - 1) % self.count,
            None => self.count - 1,
        };
        self.selected = Some(idx);
        Some(idx)
    }
}

pub struct HintManager {
    pub active: bool,
    typed: String,
    /// Whether the current activation is a gamepad-mode one. Set
    /// per activation (the mode is a config/env resolution, not a
    /// property of the page), and it changes both the JS
    /// presentation and which Rust paths keys take.
    gamepad: bool,
    nav: HintNav,
}

impl HintManager {
    pub fn new() -> Self {
        HintManager {
            active: false,
            typed: String::with_capacity(4),
            gamepad: false,
            nav: HintNav::new(),
        }
    }

    /// Inject hints into the page and start capture. In gamepad
    /// mode the page renders position-number badges with a strong
    /// selection highlight and auto-selects the first hint; the
    /// caller follows up with a visible-count query and
    /// `note_hint_count` so Rust can drive the selection.
    pub fn activate(&mut self, browser: &Browser, gamepad: bool) {
        if self.active {
            self.deactivate(browser);
        }
        self.active = true;
        self.gamepad = gamepad;
        self.typed.clear();
        self.nav.reset();
        if gamepad {
            // Mirror the page-side auto-selection of the first
            // hint; corrected by note_hint_count if the page turns
            // out to have none.
            self.nav.select_first();
        }
        browser.execute_js(HINT_JS_MODULE);
        browser.execute_js(&format!(
            "window.__iron_hints_gamepad = {}; __iron_hints_activate(); window.__iron_hints_typed = '';",
            if gamepad { "true" } else { "false" }
        ));
    }

    /// Record the visible hint count the page reported for a
    /// gamepad activation (see `__iron_hints_visible_count`).
    pub fn note_hint_count(&mut self, count: usize) {
        self.nav.set_count(count);
    }

    /// Append `c` to the typed prefix and filter visible hints.
    /// Auto-clicks + deactivates if only one hint matches (the JS
    /// side reports that back via the hint bridge — see
    /// `note_js_finished`).
    ///
    /// Characters that can't appear in a hint label are ignored
    /// entirely rather than appended: they used to filter every hint
    /// out of existence and leave the mode stuck active.
    pub fn handle_key(&mut self, c: char, browser: &Browser) {
        // Gamepad mode has no typed state at all: letters never
        // build a filter prefix (see gamepad::HintKeyClass — the
        // key handler swallows them before they get here, and this
        // guard keeps that true for any other caller).
        if self.gamepad {
            return;
        }
        let c = c.to_ascii_lowercase();
        if !HINT_CHARS.contains(c) {
            return;
        }
        self.typed.push(c);
        browser.execute_js(
            &format!("window.__iron_hints_typed = '{}'; __iron_hints_filter('{}');", self.typed, self.typed),
        );
    }

    /// Called when the page-side hint code reports it finished on
    /// its own (auto-click on a single remaining hint, or a commit
    /// click). Clears Rust-side state WITHOUT running any JS — the
    /// JS side has already torn its overlays down; this is the sync
    /// that used to be missing, after which the key handler kept
    /// swallowing keystrokes into a dead hint mode.
    pub fn note_js_finished(&mut self) {
        self.active = false;
        self.typed.clear();
        self.nav.reset();
    }

    /// Pop the last typed character and re-filter.
    pub fn handle_backspace(&mut self, browser: &Browser) {
        // No typed prefix exists in gamepad mode, so there is
        // nothing to pop.
        if self.gamepad {
            return;
        }
        if self.typed.pop().is_some() {
            let js = if self.typed.is_empty() {
                "window.__iron_hints_typed = ''; __iron_hints_filter('');".to_string()
            } else {
                format!("window.__iron_hints_typed = '{}'; __iron_hints_filter('{}');", self.typed, self.typed)
            };
            browser.execute_js(&js);
        }
    }

    /// Move selection to the next visible hint. In gamepad mode
    /// Rust owns the index (HintNav) and the page renders the
    /// absolute selection; until the count lands (or if it never
    /// does), fall back to the page-side stepping, which wraps
    /// identically.
    pub fn select_next(&mut self, browser: &Browser) {
        if self.gamepad && self.nav.count() > 0 {
            if let Some(idx) = self.nav.next() {
                browser.execute_js(&format!("__iron_hints_select_index({});", idx));
                return;
            }
        }
        browser.execute_js("__iron_hints_select_next();");
    }

    /// Move selection to the previous visible hint.
    pub fn select_prev(&mut self, browser: &Browser) {
        if self.gamepad && self.nav.count() > 0 {
            if let Some(idx) = self.nav.prev() {
                browser.execute_js(&format!("__iron_hints_select_index({});", idx));
                return;
            }
        }
        browser.execute_js("__iron_hints_select_prev();");
    }

    /// Commit the current selection (click it), or click the single visible hint.
    pub fn commit(&mut self, browser: &Browser) {
        self.active = false;
        // Guarded: after a navigation the injected module is gone,
        // and calling an undefined function would just log a JS error
        // on every mode reset.
        browser.execute_js("if (window.__iron_hints_commit) window.__iron_hints_commit();");
        self.typed.clear();
        self.nav.reset();
    }

    /// Remove all hint overlays and exit hint mode.
    pub fn deactivate(&mut self, browser: &Browser) {
        self.active = false;
        self.typed.clear();
        self.nav.reset();
        browser.execute_js("if (window.__iron_hints_deactivate) window.__iron_hints_deactivate();");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_nav_next_cycles_in_order_and_wraps() {
        let mut nav = HintNav::new();
        nav.set_count(3);
        assert_eq!(nav.next(), Some(0));
        assert_eq!(nav.next(), Some(1));
        assert_eq!(nav.next(), Some(2));
        // Wrap: last -> first.
        assert_eq!(nav.next(), Some(0));
        assert_eq!(nav.selected(), Some(0));
    }

    #[test]
    fn hint_nav_prev_wraps_from_first_to_last() {
        let mut nav = HintNav::new();
        nav.set_count(3);
        nav.select_first();
        assert_eq!(nav.prev(), Some(2));
        assert_eq!(nav.prev(), Some(1));
        assert_eq!(nav.prev(), Some(0));
        assert_eq!(nav.prev(), Some(2));
    }

    #[test]
    fn hint_nav_prev_from_no_selection_starts_at_last() {
        let mut nav = HintNav::new();
        nav.set_count(4);
        assert_eq!(nav.prev(), Some(3));
    }

    #[test]
    fn hint_nav_unknown_count_keeps_selection() {
        // Before the page reports its count (or if it never does),
        // stepping must not invent an index — the caller falls back
        // to page-side stepping instead.
        let mut nav = HintNav::new();
        assert_eq!(nav.next(), None);
        assert_eq!(nav.prev(), None);
        nav.select_first();
        assert_eq!(nav.next(), Some(0));
    }

    #[test]
    fn hint_nav_set_count_clamps_selection() {
        let mut nav = HintNav::new();
        nav.set_count(5);
        nav.select_first();
        nav.next();
        nav.next();
        nav.next();
        assert_eq!(nav.selected(), Some(3));
        nav.set_count(2);
        assert_eq!(nav.selected(), Some(1));
        nav.set_count(0);
        assert_eq!(nav.selected(), None);
    }

    #[test]
    fn hint_nav_single_hint_stays_put() {
        let mut nav = HintNav::new();
        nav.set_count(1);
        assert_eq!(nav.next(), Some(0));
        assert_eq!(nav.next(), Some(0));
        assert_eq!(nav.prev(), Some(0));
    }

    #[test]
    fn hint_nav_reset_clears_count_and_selection() {
        let mut nav = HintNav::new();
        nav.set_count(3);
        nav.next();
        nav.reset();
        assert_eq!(nav.count(), 0);
        assert_eq!(nav.selected(), None);
    }
}
