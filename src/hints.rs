use crate::engine::Browser;

/// JavaScript module for hint overlays — injected on activate, self-contained.
/// Supports:
/// - hint generation, filtering, and auto-click on single visible match
/// - selection tracking (arrow keys)
/// - commit-on-Enter (click currently selected / exact matching / last visible)
/// - badge tracking: badges are repositioned from their elements'
///   live rects on scroll/resize and on a timer while a session
///   lives, and off-viewport elements stop being matchable. A
///   badge is only a picture of an element's position at one
///   instant; pages keep moving after activation (late images,
///   fonts, lazy content, scrolling), and a stale badge sits on
///   the wrong element while its click still goes to the right
///   one — the December 2026 "hints click the wrong places"
///   failure on the handheld, reproduced on-device before this
///   tracking existed.
/// - ancestor clipping: an element's visible region is its rect
///   intersected with the viewport AND with every clipping
///   ancestor (a scrollable sidebar, chat pane, comment thread).
///   An element clipped out of view inside such a container is
///   not visible at all, however "on-screen" its raw rect looks:
///   before this, its badge rendered at the raw rect on top of
///   unrelated content and stayed followable, so the badge seen
///   on one link followed another, invisible one — the December
///   29 recurrence of the same failure, reproduced on-device in
///   both label modes.
const HINT_JS_MODULE: &str = r#"
(function() {
  const CHARS = "asdfjklghqwer";
  let _hints = [];
  let _selection = -1;
  let _reposQueued = false;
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

  // The part of `el` a user can actually see: its rect clipped
  // to the viewport and to every ancestor that clips its
  // overflow (overflow hidden/scroll/auto/clip — sidebars, chat
  // panes, comment threads, any scrollable sub-container).
  // getBoundingClientRect alone reports where the element WOULD
  // be if its containers didn't clip it; a link scrolled out of
  // its container's view still has a perfectly "on-screen" rect,
  // and a badge placed there lands on unrelated content while
  // the follow still clicks the invisible element. Returns null
  // when nothing of the element is visible — such an element
  // gets no badge and is not matchable. A partially clipped
  // element stays hintable, badged at its visible corner.
  function __iron_visible_rect(el) {
    const r = el.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return null;
    let left = Math.max(r.left, 0);
    let top = Math.max(r.top, 0);
    let right = Math.min(r.right, window.innerWidth);
    let bottom = Math.min(r.bottom, window.innerHeight);
    let p = el.parentElement;
    while (p && p !== document.documentElement) {
      const cs = getComputedStyle(p);
      const ox = cs.overflowX, oy = cs.overflowY;
      if (ox === 'hidden' || ox === 'scroll' || ox === 'auto' || ox === 'clip'
          || oy === 'hidden' || oy === 'scroll' || oy === 'auto' || oy === 'clip') {
        const pr = p.getBoundingClientRect();
        if (pr.left > left) left = pr.left;
        if (pr.top > top) top = pr.top;
        if (pr.right < right) right = pr.right;
        if (pr.bottom < bottom) bottom = pr.bottom;
        if (right <= left || bottom <= top) return null;
      }
      p = p.parentElement;
    }
    if (right <= left || bottom <= top) return null;
    return { left: left, top: top };
  }

  // Gamepad mode: labels are button-token sequences from
  // window.__iron_hint_tokens (set by Rust from
  // gamepad::TOKENS before activation). Same generation scheme as
  // gamepad::gamepad_labels in Rust — singles first, then
  // 2/3/4-token labels with earlier positions varying slowest —
  // and the two must agree: Rust prefix-matches the entered
  // sequence against exactly these strings.
  function gamepadLabels(count) {
    const T = window.__iron_hint_tokens || [];
    const out = [];
    if (T.length === 0) return out;
    for (const t of T) { out.push(t); if (out.length >= count) return out; }
    for (let len = 2; len <= 4; len++) {
      const idx = new Array(len).fill(0);
      for (;;) {
        out.push(idx.map(function(i) { return T[i]; }).join(''));
        if (out.length >= count) return out;
        let p = len - 1;
        while (p >= 0 && ++idx[p] === T.length) { idx[p] = 0; p--; }
        if (p < 0) break;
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
    const lbls = gp ? gamepadLabels(els.length) : labels(els.length);
    _hints = [];
    _selection = -1;
    let i = 0;
    for (const el of els) {
      if (i >= lbls.length) break;
      if (el.offsetParent === null) continue;
      // Only elements with a visible region get a badge — the
      // visible rect already excludes off-viewport, collapsed,
      // and ancestor-clipped elements (see __iron_visible_rect).
      const rect = __iron_visible_rect(el);
      if (!rect) continue;
      const label = lbls[i++];
      const div = document.createElement('div');
      div.className = '__iron_hint';
      // The badge shows the label itself in both modes: keyboard
      // letters in keyboard mode, button tokens in gamepad mode
      // ("RBa" — the buttons to press, in order).
      div.textContent = label;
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
      // Track each hint's raw label, element, and DOM node.
      // `onscreen` is maintained by __iron_hints_reposition: a
      // hint whose element is off-viewport (or gone) is not
      // matchable, because its badge cannot be seen where the
      // element actually is.
      _hints.push({ el: el, label: label, div: div, visible: true, onscreen: true });
      document.body.appendChild(div);
    }
    // Badges are positioned from each element's visible rect at
    // activation time, but a real page is not finished moving
    // when hints come up: images and fonts land late, lazy
    // content pushes rows down, and scrolling moves everything.
    // A badge left at its activation coordinates ends up sitting
    // on a DIFFERENT element while its click still goes to the
    // element it was assigned to — the "hints click the wrong
    // places" failure. Track the elements instead: reposition
    // on scroll and resize immediately, and re-check on a timer
    // while the session lives so layout shift is caught too.
    window.addEventListener('scroll', __iron_hints_on_move, true);
    window.addEventListener('resize', __iron_hints_on_move);
    if (window.__iron_hint_track_timer) clearInterval(window.__iron_hint_track_timer);
    window.__iron_hint_track_timer = setInterval(window.__iron_hints_reposition, 250);
    if (gp) {
      // The entered-sequence readout: gamepad mode's equivalent
      // of watching your typed prefix in keyboard mode. Shows the
      // tokens pressed so far ("RB a") at the bottom of the
      // viewport; hidden until the first token lands. Rust drives
      // it via __iron_hints_seq.
      const seq = document.createElement('div');
      seq.className = '__iron_hint_seq';
      seq.style.cssText = [
        'position:fixed',
        'z-index:2147483647',
        'left:50%',
        'bottom:18px',
        'transform:translateX(-50%)',
        'background:#0C070D',
        'color:#A8E000',
        'font:bold 16px monospace',
        'padding:4px 14px',
        'border:2px solid #6B3FA0',
        'border-radius:6px',
        'pointer-events:none',
        'box-shadow:0 2px 6px rgba(0,0,0,.5)',
        'display:none',
      ].join(';');
      document.body.appendChild(seq);
      window.__iron_hint_seq_el = seq;
    }
    __iron_hints_update_selection();
  };

  // Gamepad mode: show the partially-entered token sequence in the
  // readout ("" hides it). Called by Rust on every token push/pop.
  window.__iron_hints_seq = function(text) {
    const el = window.__iron_hint_seq_el;
    if (!el) return;
    el.textContent = text;
    el.style.display = text ? '' : 'none';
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

  // Scroll/resize handler: coalesce bursts through rAF — a
  // scroll produces a stream of events and one reposition per
  // frame is plenty.
  function __iron_hints_on_move() {
    if (_reposQueued) return;
    _reposQueued = true;
    requestAnimationFrame(function() {
      _reposQueued = false;
      window.__iron_hints_reposition();
    });
  }

  // Re-derive every badge's position from its element's CURRENT
  // visible rect, and refresh which hints are matchable. A hint
  // is matchable only while some of its element can actually be
  // seen: an element that scrolled out of the viewport, scrolled
  // out of a clipping container's view, collapsed, or left the
  // DOM must not be followable, because the user cannot see its
  // badge where the element now is. The refresh runs through
  // the filter WITHOUT its follow side effect — a page settling
  // may reduce the on-screen matches to one, and that must never
  // click anything by itself; only a keypress (the filter
  // proper, or commit) may follow a hint.
  window.__iron_hints_reposition = function() {
    if (_hints.length === 0) return;
    for (const h of _hints) {
      if (!h.el.isConnected) {
        h.onscreen = false;
        h.div.style.display = 'none';
        continue;
      }
      const rect = __iron_visible_rect(h.el);
      if (!rect) {
        h.onscreen = false;
        h.div.style.display = 'none';
        continue;
      }
      h.onscreen = true;
      h.div.style.left = rect.left + 'px';
      h.div.style.top = rect.top + 'px';
    }
    __iron_hints_apply(window.__iron_hints_typed, false);
  };

  // The one place badge visibility is decided: a hint shows when
  // its label matches the typed prefix AND its element is on
  // screen. `mayFollow` is the filter's auto-click on a single
  // remaining match; reposition passes false (see above).
  function __iron_hints_apply(prefix, mayFollow) {
    let visible = 0;
    let last = null;
    for (const h of _hints) {
      if (h.onscreen && h.label.startsWith(prefix)) {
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
    if (mayFollow && visible === 1 && last) {
      last.el.click();
      window.__iron_hints_deactivate();
      window.__iron_hints_notify_done();
    }
  }

  window.__iron_hints_filter = function(prefix) {
    __iron_hints_apply(prefix, true);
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
      // Gamepad mode has no selection to render: feedback is the
      // narrowing badge set plus the sequence readout. (Falling
      // through would also be a no-op — nothing is ever marked
      // selected, and the cssText surgery below targets the
      // keyboard badge colours — but the early return keeps that
      // true by construction, not by luck.)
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
    window.removeEventListener('scroll', __iron_hints_on_move, true);
    window.removeEventListener('resize', __iron_hints_on_move);
    if (window.__iron_hint_track_timer) {
      clearInterval(window.__iron_hint_track_timer);
      window.__iron_hint_track_timer = null;
    }
    if (window.__iron_hint_focus_trap) {
      document.removeEventListener('focus', window.__iron_hint_focus_trap, true);
      window.__iron_hint_focus_trap = null;
    }
    for (const h of _hints) h.div.remove();
    if (window.__iron_hint_seq_el) {
      window.__iron_hint_seq_el.remove();
      window.__iron_hint_seq_el = null;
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

pub struct HintManager {
    pub active: bool,
    typed: String,
    /// Whether the current activation is a gamepad-mode one. Set
    /// per activation (the mode is a config/env resolution, not a
    /// property of the page), and it changes both the JS
    /// presentation and which Rust paths keys take.
    gamepad: bool,
    /// Gamepad mode: the token sequence entered so far. `typed`
    /// mirrors its concatenation — the JS filter and commit match
    /// on that string exactly as they match keyboard mode's typed
    /// letters, because token labels are prefix-free
    /// concatenations (see gamepad::TOKENS).
    seq: crate::gamepad::Sequence,
}

impl HintManager {
    pub fn new() -> Self {
        HintManager {
            active: false,
            typed: String::with_capacity(4),
            gamepad: false,
            seq: crate::gamepad::Sequence::new(),
        }
    }

    /// Inject hints into the page and start capture. In gamepad
    /// mode the page renders button-token labels ("RBa") instead
    /// of keyboard letters; the token list is handed to the page
    /// here, from gamepad::TOKENS, so the labels the page
    /// generates are the labels Rust matches against.
    pub fn activate(&mut self, browser: &Browser, gamepad: bool) {
        if self.active {
            self.deactivate(browser);
        }
        self.active = true;
        self.gamepad = gamepad;
        self.typed.clear();
        self.seq.clear();
        browser.execute_js(HINT_JS_MODULE);
        if gamepad {
            let tokens_js = crate::gamepad::TOKENS
                .iter()
                .map(|t| format!("'{}'", t))
                .collect::<Vec<_>>()
                .join(",");
            browser.execute_js(&format!(
                "window.__iron_hint_tokens = [{}]; window.__iron_hints_gamepad = true; __iron_hints_activate(); window.__iron_hints_typed = '';",
                tokens_js
            ));
        } else {
            browser.execute_js(
                "window.__iron_hints_gamepad = false; __iron_hints_activate(); window.__iron_hints_typed = '';",
            );
        }
    }

    /// Gamepad mode: record one pressed button token and narrow
    /// the hint set to labels starting with the entered sequence —
    /// the exact analogue of `handle_key` for a typed letter,
    /// including the filter's auto-follow when one hint remains.
    pub fn handle_token(&mut self, token: &'static str, browser: &Browser) {
        if !self.gamepad {
            return;
        }
        self.seq.push(token);
        self.typed = self.seq.prefix();
        browser.execute_js(&format!(
            "window.__iron_hints_typed = '{}'; __iron_hints_filter('{}'); __iron_hints_seq('{}');",
            self.typed,
            self.typed,
            self.seq.display()
        ));
    }

    /// Gamepad mode: unwind the last entered token and re-filter
    /// (the analogue of `handle_backspace` for letters).
    pub fn handle_token_backspace(&mut self, browser: &Browser) {
        if !self.gamepad {
            return;
        }
        if self.seq.pop().is_some() {
            self.typed = self.seq.prefix();
            browser.execute_js(&format!(
                "window.__iron_hints_typed = '{}'; __iron_hints_filter('{}'); __iron_hints_seq('{}');",
                self.typed,
                self.typed,
                self.seq.display()
            ));
        }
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
        // Gamepad mode's prefix is built from button tokens via
        // handle_token, never from letter keys: a letter keypress
        // in a gamepad session is some other device talking, and
        // letting it filter would mix two alphabets in one
        // sequence. The key handler routes gamepad keys to
        // handle_token before they get here; this guard keeps the
        // invariant for any other caller.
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
        self.seq.clear();
    }

    /// Pop the last typed character and re-filter.
    pub fn handle_backspace(&mut self, browser: &Browser) {
        // Gamepad mode pops whole tokens, not characters — see
        // handle_token_backspace, which is what the key handler
        // calls there.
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

    /// Move selection to the next visible hint (keyboard mode's
    /// arrow-key selection; gamepad mode has no selection — its
    /// keys are tokens, routed to handle_token by the key handler).
    pub fn select_next(&mut self, browser: &Browser) {
        browser.execute_js("__iron_hints_select_next();");
    }

    /// Move selection to the previous visible hint.
    pub fn select_prev(&mut self, browser: &Browser) {
        browser.execute_js("__iron_hints_select_prev();");
    }

    /// Commit: follow the hint the entered sequence exactly
    /// matches (or the selected / single remaining hint in
    /// keyboard mode). Shared by both modes — in gamepad mode the
    /// "typed" string is the token concatenation, and exact-match
    /// against it is how a short label that prefixes longer ones
    /// gets followed (Enter on a keyboard, R3 on the pad).
    pub fn commit(&mut self, browser: &Browser) {
        self.active = false;
        // Guarded: after a navigation the injected module is gone,
        // and calling an undefined function would just log a JS error
        // on every mode reset.
        browser.execute_js("if (window.__iron_hints_commit) window.__iron_hints_commit();");
        self.typed.clear();
        self.seq.clear();
    }

    /// Remove all hint overlays and exit hint mode.
    pub fn deactivate(&mut self, browser: &Browser) {
        self.active = false;
        self.typed.clear();
        self.seq.clear();
        browser.execute_js("if (window.__iron_hints_deactivate) window.__iron_hints_deactivate();");
    }
}

#[cfg(test)]
mod tests {
    use super::HINT_JS_MODULE;

    // The badge-tracking machinery is JS inside a WebKit page, so
    // it has no Rust-callable surface to unit-test; these pins
    // keep the wiring from being quietly dropped in a future
    // edit of the module. The behavioural proof is on-device
    // (activate hints on a page whose layout shifts after
    // activation; the badges must stay on their elements and a
    // code must follow the element its badge is seen on).
    #[test]
    fn hint_module_tracks_badge_positions() {
        // Reposition derives badge placement from the element's
        // live rect, not the activation-time snapshot.
        assert!(HINT_JS_MODULE.contains("__iron_hints_reposition"));
        assert!(HINT_JS_MODULE.contains("getBoundingClientRect"));
        // Scroll and resize reposition immediately; the timer
        // catches layout shift (late images/fonts) that fires
        // neither.
        assert!(HINT_JS_MODULE.contains("addEventListener('scroll', __iron_hints_on_move, true)"));
        assert!(HINT_JS_MODULE.contains("addEventListener('resize', __iron_hints_on_move)"));
        assert!(HINT_JS_MODULE.contains("setInterval(window.__iron_hints_reposition, 250)"));
        // Deactivation tears the tracking down again — listeners
        // and timer must not outlive the session.
        assert!(HINT_JS_MODULE.contains("removeEventListener('scroll', __iron_hints_on_move, true)"));
        assert!(HINT_JS_MODULE.contains("removeEventListener('resize', __iron_hints_on_move)"));
        assert!(HINT_JS_MODULE.contains("clearInterval(window.__iron_hint_track_timer)"));
    }

    #[test]
    fn hint_visibility_accounts_for_ancestor_clipping() {
        // Visibility is decided by the visible-rect helper: the
        // element's rect intersected with the viewport and with
        // every clipping ancestor. An element scrolled out of a
        // scrollable container's view has an on-screen raw rect
        // but no visible region; badging it anyway put its badge
        // on unrelated content while the follow clicked the
        // invisible element (the Dec 29 recurrence, reproduced
        // on-device in both label modes).
        assert!(HINT_JS_MODULE.contains("function __iron_visible_rect(el)"));
        assert!(HINT_JS_MODULE.contains("getComputedStyle(p)"));
        assert!(HINT_JS_MODULE.contains("cs.overflowX"));
        assert!(HINT_JS_MODULE.contains("cs.overflowY"));
        // Both decision points use it: activation (no badge, no
        // label consumed) and reposition (a container scrolling
        // mid-session unmatches the clipped hint).
        assert!(HINT_JS_MODULE.contains("const rect = __iron_visible_rect(el);"));
        assert!(HINT_JS_MODULE.contains("const rect = __iron_visible_rect(h.el);"));
        // The raw-rect viewport test it replaced must not creep
        // back as a second, divergent visibility rule.
        assert!(!HINT_JS_MODULE.contains("rect.top < 0 || rect.left < 0"));
        assert!(!HINT_JS_MODULE.contains("h.onscreen = rect.bottom > 0"));
    }

    #[test]
    fn hint_matching_requires_element_on_screen() {
        // The visibility decision is shared and onscreen-gated:
        // an off-viewport element's hint neither shows nor
        // counts toward the single-match auto-follow.
        assert!(HINT_JS_MODULE.contains("h.onscreen && h.label.startsWith(prefix)"));
        // The follow side effect belongs to keypress-driven
        // filtering only; reposition refreshes through the same
        // path with mayFollow = false so a settling page can
        // never click anything by itself.
        assert!(HINT_JS_MODULE.contains("__iron_hints_apply(window.__iron_hints_typed, false)"));
        assert!(HINT_JS_MODULE.contains("if (mayFollow && visible === 1 && last)"));
    }
}
