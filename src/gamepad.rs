//! Gamepad mode: Iron-side behaviour changes for console-style
//! input on the handheld. See docs/gamepad-mode.md for the design.
//!
//! The pad reaches Iron as ordinary key events (InputPlumber/Tongs
//! translate buttons to keys); there is no raw-gamepad API in the
//! stack. Gamepad hint mode is Iron's keyboard hint system with a
//! gamepad alphabet: hint labels are sequences of button tokens
//! (Gabriel's design, 2026-12-28 — "instead of a hint saying 'sa',
//! it might say 'ba'"), the user presses the buttons, and Iron
//! prefix-matches the entered sequence exactly the way keyboard
//! mode matches typed letters.
//!
//! This module holds the mode's pure logic — gating, the token
//! alphabet, the key-event → token translation, label generation,
//! and the entered-sequence state — separate from GTK and the
//! page, so it is unit-testable like the rest of Iron's mode logic.

/// Resolve whether gamepad mode is on, from the config field and
/// the `IRON_GAMEPAD_MODE` environment override.
///
/// A recognised env value wins over config (so a launch can force
/// the mode either way without editing the file); an unrecognised
/// or unset env value defers to config. Never guessed: an env var
/// like `IRON_GAMEPAD_MODE=banana` means "no opinion", not "on".
pub fn resolve_gamepad_mode(config_on: bool, env: Option<&str>) -> bool {
    match env {
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true,
            "0" | "false" | "off" | "no" => false,
            _ => config_on,
        },
        None => config_on,
    }
}

/// The gamepad hint alphabet, in label-assignment order: face
/// buttons, bumpers, triggers, D-pad. Order matters — it decides
/// which links get the shortest labels, exactly as the character
/// order in hints::HINT_CHARS does for keyboard mode.
///
/// The set is prefix-free (no token is a prefix of another: the
/// one-character tokens are a/b/x/y, and every multi-character
/// token starts with L, R, U, or D), so a concatenated label
/// tokenizes back into its buttons unambiguously — see
/// `tokenize`. Spellings are Gabriel's: face buttons lowercase,
/// the rest as the pad names them (RB, LB, RT, UP…).
pub const TOKENS: [&str; 12] = [
    "a", "b", "x", "y", "LB", "RB", "LT", "RT", "UP", "DOWN", "LEFT", "RIGHT",
];

/// Translate a key event to a gamepad hint token, or `None` when
/// the key is not one of the token buttons.
///
/// The mapping is the niello-keys profile (the Tongs "Iron layer"
/// on the handheld, read from the live profile on Gabriel's Ally,
/// 2026-12-28) — the layer the pad is in when Iron is being driven:
///
/// | button | keys the profile sends | Iron sees        |
/// |--------|------------------------|------------------|
/// | A      | Ctrl+F                 | f + ctrl         |
/// | B      | /                      | slash            |
/// | X      | Ctrl+R                 | r + ctrl         |
/// | Y      | Shift+;                | colon + shift    |
/// | LB     | Ctrl+D                 | d + ctrl         |
/// | RB     | Ctrl+N                 | n + ctrl         |
/// | LT     | Ctrl+\\                | \\ + ctrl        |
/// | RT     | Ctrl+I                 | i + ctrl         |
/// | D-Up   | PageUp                 | pageup           |
/// | D-Down | PageDown               | pagedown         |
/// | D-Left | Alt+Left               | left + alt       |
/// | D-Right| Alt+Right              | right + alt      |
///
/// `key_name` is the normalised name the config matcher uses
/// (`Config::keyval_to_string`); the modifier booleans must match
/// EXACTLY (a Ctrl+Shift+F is not the A button), the same exactness
/// rule config bindings use. Buttons whose profile targets are
/// dbus actions (Guide, View, Menu, L3) never reach Iron as keys
/// and so have no token; stick directions send scroll/tab keys and
/// are not tokens either.
pub fn token_for_key(key_name: &str, ctrl: bool, alt: bool, shift: bool) -> Option<&'static str> {
    match (key_name, ctrl, alt, shift) {
        ("f", true, false, false) => Some("a"),
        ("slash", false, false, false) => Some("b"),
        ("r", true, false, false) => Some("x"),
        // Y sends Shift+Semicolon; GDK reports the shifted keysym
        // (colon on a US layout). Accept the unshifted name too, in
        // case a layout reports it that way.
        ("colon", false, false, true) => Some("y"),
        ("semicolon", false, false, true) => Some("y"),
        ("d", true, false, false) => Some("LB"),
        ("n", true, false, false) => Some("RB"),
        ("\\", true, false, false) => Some("LT"),
        ("i", true, false, false) => Some("RT"),
        ("pageup", false, false, false) => Some("UP"),
        ("pagedown", false, false, false) => Some("DOWN"),
        ("left", false, true, false) => Some("LEFT"),
        ("right", false, true, false) => Some("RIGHT"),
        _ => None,
    }
}

/// Generate `count` hint labels from the token alphabet, in the
/// same scheme keyboard mode's JS `labels()` uses: every 1-token
/// label first (in TOKENS order), then every 2-token label
/// (earlier positions vary slowest: aa, ab, …, aRIGHT, ba, …),
/// then 3-token, then 4-token. Label length therefore scales with
/// how many targets the page has — 1 token covers 12 targets,
/// 2 cover 156, 3 cover 1,884, 4 cover 22,620 — exactly as
/// keyboard labels lengthen from 1 to 2 characters.
///
/// The JS side generates identical labels from the same token list
/// (`gamepadLabels` in hints.rs); the two implementations must
/// agree, and the tests here pin the scheme.
pub fn gamepad_labels(count: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(count);
    if count == 0 {
        return out;
    }
    for t in TOKENS {
        out.push(t.to_string());
        if out.len() >= count {
            return out;
        }
    }
    for len in 2..=4usize {
        // Odometer over TOKENS indices, last position fastest —
        // the same order as nested loops with the first token
        // outermost.
        let mut idx = vec![0usize; len];
        'gen: loop {
            out.push(idx.iter().map(|&i| TOKENS[i]).collect());
            if out.len() >= count {
                return out;
            }
            let mut p = len;
            loop {
                if p == 0 {
                    break 'gen; // this length exhausted; move on
                }
                p -= 1;
                idx[p] += 1;
                if idx[p] < TOKENS.len() {
                    break;
                }
                idx[p] = 0;
            }
        }
    }
    out
}

/// Split a concatenated label back into its tokens, longest match
/// first. Because TOKENS is prefix-free this is exact: every
/// generated label tokenizes to the token sequence that produced
/// it. Returns `None` for a string that is not a token sequence.
/// (Runtime input never needs this — Iron builds the entered
/// sequence token by token as keys arrive — it exists to prove the
/// alphabet unambiguous, in tests.)
pub fn tokenize(seq: &str) -> Option<Vec<&'static str>> {
    // Longest tokens first so e.g. "RIGHT" wins over any shorter
    // candidate at the same position.
    let mut by_len: Vec<&'static str> = TOKENS.to_vec();
    by_len.sort_by_key(|t| std::cmp::Reverse(t.len()));
    let mut out = Vec::new();
    let mut rest = seq;
    while !rest.is_empty() {
        let tok = by_len.iter().find(|t| rest.starts_with(**t))?;
        out.push(*tok);
        rest = &rest[tok.len()..];
    }
    Some(out)
}

/// The sequence of tokens entered so far in a gamepad hint
/// session. Iron matches `prefix()` against the hint labels the
/// same way keyboard mode matches its typed string; `tokens()`
/// joined with spaces is what the on-page sequence readout shows.
#[derive(Debug, Default)]
pub struct Sequence {
    tokens: Vec<&'static str>,
}

impl Sequence {
    pub fn new() -> Self {
        Sequence::default()
    }

    pub fn push(&mut self, token: &'static str) {
        self.tokens.push(token);
    }

    /// Remove the last token (the gamepad Backspace). Returns it,
    /// or `None` when the sequence was already empty.
    pub fn pop(&mut self) -> Option<&'static str> {
        self.tokens.pop()
    }

    pub fn clear(&mut self) {
        self.tokens.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// The labels are stored concatenated, so the match string is
    /// the tokens concatenated: ["RB", "a"] → "RBa".
    pub fn prefix(&self) -> String {
        self.tokens.concat()
    }

    /// Human-readable form for the on-page readout: "RB a".
    pub fn display(&self) -> String {
        self.tokens.join(" ")
    }

    pub fn tokens(&self) -> &[&'static str] {
        &self.tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Mode gating: resolve_gamepad_mode ---

    #[test]
    fn gamepad_env_unset_defers_to_config() {
        assert!(resolve_gamepad_mode(true, None));
        assert!(!resolve_gamepad_mode(false, None));
    }

    #[test]
    fn gamepad_env_on_forces_on_over_config_off() {
        for v in ["1", "true", "on", "yes", "TRUE", " On "] {
            assert!(resolve_gamepad_mode(false, Some(v)), "env {v:?} must force on");
        }
    }

    #[test]
    fn gamepad_env_off_forces_off_over_config_on() {
        for v in ["0", "false", "off", "no", "FALSE", " Off "] {
            assert!(!resolve_gamepad_mode(true, Some(v)), "env {v:?} must force off");
        }
    }

    #[test]
    fn gamepad_env_unrecognised_defers_to_config() {
        assert!(resolve_gamepad_mode(true, Some("banana")));
        assert!(!resolve_gamepad_mode(false, Some("banana")));
        assert!(resolve_gamepad_mode(true, Some("")));
        assert!(!resolve_gamepad_mode(false, Some("")));
    }

    // --- Token translation: token_for_key ---

    #[test]
    fn token_table_matches_niello_keys_profile() {
        // Face buttons.
        assert_eq!(token_for_key("f", true, false, false), Some("a"));
        assert_eq!(token_for_key("slash", false, false, false), Some("b"));
        assert_eq!(token_for_key("r", true, false, false), Some("x"));
        assert_eq!(token_for_key("colon", false, false, true), Some("y"));
        assert_eq!(token_for_key("semicolon", false, false, true), Some("y"));
        // Bumpers and triggers.
        assert_eq!(token_for_key("d", true, false, false), Some("LB"));
        assert_eq!(token_for_key("n", true, false, false), Some("RB"));
        assert_eq!(token_for_key("\\", true, false, false), Some("LT"));
        assert_eq!(token_for_key("i", true, false, false), Some("RT"));
        // D-pad.
        assert_eq!(token_for_key("pageup", false, false, false), Some("UP"));
        assert_eq!(token_for_key("pagedown", false, false, false), Some("DOWN"));
        assert_eq!(token_for_key("left", false, true, false), Some("LEFT"));
        assert_eq!(token_for_key("right", false, true, false), Some("RIGHT"));
    }

    #[test]
    fn token_matching_is_modifier_exact() {
        // The same key without the profile's modifier is a
        // different input entirely (plain f is just a letter).
        assert_eq!(token_for_key("f", false, false, false), None);
        assert_eq!(token_for_key("r", false, false, false), None);
        assert_eq!(token_for_key("left", false, false, false), None);
        // Extra modifiers break the match too.
        assert_eq!(token_for_key("f", true, false, true), None);
        assert_eq!(token_for_key("n", true, true, false), None);
        assert_eq!(token_for_key("pageup", true, false, false), None);
        // Non-token keys: Escape and Return are handled by the
        // caller (cancel / commit), letters are not buttons.
        assert_eq!(token_for_key("escape", false, false, false), None);
        assert_eq!(token_for_key("return", false, false, false), None);
        assert_eq!(token_for_key("a", false, false, false), None);
        // R3 (Ctrl+Comma, the settings combo) is the caller's
        // commit key, not a token.
        assert_eq!(token_for_key("comma", true, false, false), None);
    }

    // --- Label generation ---

    #[test]
    fn labels_start_with_single_tokens_in_alphabet_order() {
        let labels = gamepad_labels(12);
        let expected: Vec<String> = TOKENS.iter().map(|s| s.to_string()).collect();
        assert_eq!(labels, expected);
        // Gabriel's examples are all generatable labels (the
        // 4-token ones sit past index 2000 — "abxy" is label
        // 2056 — so the check uses a set that reaches them).
        let big = gamepad_labels(3000);
        for ex in ["ba", "RBa", "LBy", "RTx", "UPb", "abxy", "axRBUP"] {
            assert!(big.contains(&ex.to_string()), "example {ex} must be a label");
        }
    }

    #[test]
    fn labels_scale_in_length_with_target_count() {
        // 12 targets: all labels are 1 token.
        let l12 = gamepad_labels(12);
        assert!(l12.iter().all(|l| tokenize(l).unwrap().len() == 1));
        // 13th label is the first 2-token one.
        let l13 = gamepad_labels(13);
        assert_eq!(l13[12], "aa");
        // Pairs run aa, ab, ax, ay, aLB, … (first token outermost).
        let l20 = gamepad_labels(20);
        assert_eq!(l20[13], "ab");
        assert_eq!(l20[14], "ax");
        assert_eq!(l20[15], "ay");
        assert_eq!(l20[16], "aLB");
        // 156 = 12 + 144: first 3-token label follows.
        let l157 = gamepad_labels(157);
        assert_eq!(l157[156], "aaa");
        assert_eq!(tokenize(&l157[156]).unwrap().len(), 3);
        // 1884 = 156 + 1728: first 4-token label follows.
        let l1885 = gamepad_labels(1885);
        assert_eq!(l1885[1884], "aaaa");
        assert_eq!(tokenize(&l1885[1884]).unwrap().len(), 4);
    }

    #[test]
    fn labels_are_unique_and_tokenize_back() {
        let labels = gamepad_labels(2000);
        let mut sorted = labels.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), labels.len(), "labels must be unique");
        // Every label splits back into exactly the tokens that
        // generated it — the alphabet is unambiguous even though
        // tokens have different lengths ("RBa" = RB + a, never
        // R + B + a: R and B are not tokens).
        for label in &labels {
            let toks = tokenize(label).unwrap_or_else(|| panic!("label {label} must tokenize"));
            assert_eq!(toks.concat(), *label);
        }
        assert_eq!(tokenize("RBa").unwrap(), vec!["RB", "a"]);
        assert_eq!(tokenize("axRBUP").unwrap(), vec!["a", "x", "RB", "UP"]);
        assert_eq!(tokenize("LBy").unwrap(), vec!["LB", "y"]);
        assert_eq!(tokenize("DOWN").unwrap(), vec!["DOWN"]);
        // Not token sequences: stray letters and lone token heads.
        assert_eq!(tokenize("q"), None);
        assert_eq!(tokenize("R"), None);
        assert_eq!(tokenize("aR"), None);
    }

    // --- Prefix narrowing over the label set (the JS filter's
    // semantics, exercised against generated labels) ---

    fn visible<'a>(labels: &'a [String], prefix: &str) -> Vec<&'a String> {
        labels.iter().filter(|l| l.starts_with(prefix)).collect()
    }

    #[test]
    fn prefix_narrowing_mirrors_keyboard_filter() {
        let labels = gamepad_labels(200);
        // Empty sequence: everything visible.
        assert_eq!(visible(&labels, "").len(), 200);
        // One token in: only that token's family remains,
        // including the 1-token label itself (commit-by-Enter/R3
        // exists for exactly this, as in keyboard mode).
        let after_a = visible(&labels, "a");
        assert!(after_a.iter().all(|l| l.starts_with('a')));
        assert!(after_a.contains(&&"a".to_string()));
        assert!(after_a.len() < 200);
        // Two tokens: "ax" leaves the ax family only.
        let after_ax = visible(&labels, "ax");
        assert!(after_ax.iter().all(|l| l.starts_with("ax")));
        assert!(after_ax.contains(&&"ax".to_string()));
        assert!(after_ax.len() < after_a.len());
        // A completed 3-token label with no longer extensions in
        // range narrows to exactly itself — the single-match case
        // the filter auto-follows.
        let labels3 = gamepad_labels(200);
        let target = "axRB".to_string();
        assert!(labels3.contains(&target));
        let only = visible(&labels3, "axRB");
        assert_eq!(only, vec![&target]);
        // A 4-token label at the max length can have no extensions:
        // typing it fully always leaves exactly one candidate.
        let labels4 = gamepad_labels(2000);
        let target4 = "axRB".to_string();
        assert_eq!(visible(&labels4, &target4), vec![&target4]);
        let t4 = "aaaa".to_string();
        assert_eq!(visible(&labels4, &t4), vec![&t4]);
    }

    // --- Entered sequence state ---

    #[test]
    fn sequence_builds_prefix_and_display() {
        let mut seq = Sequence::new();
        assert!(seq.is_empty());
        assert_eq!(seq.prefix(), "");
        seq.push("RB");
        seq.push("a");
        assert_eq!(seq.prefix(), "RBa");
        assert_eq!(seq.display(), "RB a");
        assert_eq!(seq.tokens(), &["RB", "a"]);
        seq.push("UP");
        assert_eq!(seq.prefix(), "RBaUP");
        assert_eq!(seq.display(), "RB a UP");
    }

    #[test]
    fn sequence_pop_unwinds_one_token_at_a_time() {
        let mut seq = Sequence::new();
        seq.push("a");
        seq.push("LB");
        assert_eq!(seq.pop(), Some("LB"));
        assert_eq!(seq.prefix(), "a");
        assert_eq!(seq.pop(), Some("a"));
        assert_eq!(seq.pop(), None);
        assert!(seq.is_empty());
        seq.push("x");
        seq.clear();
        assert!(seq.is_empty());
        assert_eq!(seq.prefix(), "");
    }
}
