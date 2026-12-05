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
      div.textContent = label;
      div.style.cssText = [
        'position:fixed',
        'z-index:2147483647',
        'background:#ffdd57',
        'color:#111',
        'font:bold 11px monospace',
        'padding:1px 4px',
        'border-radius:3px',
        'pointer-events:none',
        'box-shadow:0 1px 3px rgba(0,0,0,.4)',
        'left:' + Math.max(0, rect.left) + 'px',
        'top:' + Math.max(0, rect.top) + 'px',
      ].join(';');
      // Track each hint's raw label, element, and DOM node
      _hints.push({ el: el, label: label, div: div, visible: true });
      document.body.appendChild(div);
    }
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
    for (const h of _hints) h.div.remove();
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

pub struct HintManager {
    pub active: bool,
    typed: String,
}

impl HintManager {
    pub fn new() -> Self {
        HintManager {
            active: false,
            typed: String::with_capacity(4),
        }
    }

    /// Inject hints into the page and start capture.
    pub fn activate(&mut self, browser: &Browser) {
        if self.active {
            self.deactivate(browser);
        }
        self.active = true;
        self.typed.clear();
        browser.execute_js(HINT_JS_MODULE);
        browser.execute_js("__iron_hints_activate(); window.__iron_hints_typed = '';");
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
    }

    /// Pop the last typed character and re-filter.
    pub fn handle_backspace(&mut self, browser: &Browser) {
        if self.typed.pop().is_some() {
            let js = if self.typed.is_empty() {
                "window.__iron_hints_typed = ''; __iron_hints_filter('');".to_string()
            } else {
                format!("window.__iron_hints_typed = '{}'; __iron_hints_filter('{}');", self.typed, self.typed)
            };
            browser.execute_js(&js);
        }
    }

    /// Move selection to the next visible hint.
    pub fn select_next(&mut self, browser: &Browser) {
        browser.execute_js("__iron_hints_select_next();");
    }

    /// Move selection to the previous visible hint.
    pub fn select_prev(&mut self, browser: &Browser) {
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
    }

    /// Remove all hint overlays and exit hint mode.
    pub fn deactivate(&mut self, browser: &Browser) {
        self.active = false;
        self.typed.clear();
        browser.execute_js("if (window.__iron_hints_deactivate) window.__iron_hints_deactivate();");
    }
}
