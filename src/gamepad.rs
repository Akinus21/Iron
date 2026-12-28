//! Gamepad mode: Iron-side behaviour changes for console-style
//! input on the handheld. See docs/gamepad-mode.md for the design.
//!
//! The pad reaches Iron as ordinary key events (InputPlumber/Tongs
//! translate buttons to keys); there is no raw-gamepad API in the
//! stack. This module holds the mode's pure decision logic —
//! whether the mode is on, and what a key *means* while gamepad
//! hint mode is active — separate from GTK and the page, so it is
//! unit-testable like the rest of Iron's mode logic.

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

/// What a keypress means while gamepad hint mode is active.
///
/// The defining property of the mode: there is no `TypeLetter`
/// variant. Letters are `Swallow`ed like every other unbound key —
/// hint selection is navigation-only, so a letter keypress (which
/// on the pad is some button's translated output, or a real
/// keyboard's) can never start a filter prefix the user then has
/// no way to complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintKeyClass {
    /// Step to the next visible hint (wraps at the end).
    Next,
    /// Step to the previous visible hint (wraps at the start).
    Prev,
    /// Follow the currently selected hint.
    Commit,
    /// Leave hint mode without following anything.
    Cancel,
    /// Consume the key, change nothing. Pure modifier presses land
    /// here too — brushing a modifier must not disturb the mode.
    Swallow,
}

/// Classify a key for gamepad hint mode. `key_name` is the same
/// normalised name the config matcher uses
/// (`Config::keyval_to_string`: "down", "tab", "return", "f", …);
/// `shift` is whether Shift was held (only Tab's meaning depends
/// on it: Shift+Tab steps backwards, matching every other
/// navigation UI).
pub fn classify_hint_key(key_name: &str, shift: bool) -> HintKeyClass {
    match key_name {
        "down" | "right" => HintKeyClass::Next,
        "up" | "left" => HintKeyClass::Prev,
        "tab" => {
            if shift {
                HintKeyClass::Prev
            } else {
                HintKeyClass::Next
            }
        }
        "return" | "kp-enter" | "iso-enter" => HintKeyClass::Commit,
        "escape" => HintKeyClass::Cancel,
        _ => HintKeyClass::Swallow,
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

    // --- Hint key classification ---

    #[test]
    fn gamepad_hint_arrows_step_selection() {
        assert_eq!(classify_hint_key("down", false), HintKeyClass::Next);
        assert_eq!(classify_hint_key("right", false), HintKeyClass::Next);
        assert_eq!(classify_hint_key("up", false), HintKeyClass::Prev);
        assert_eq!(classify_hint_key("left", false), HintKeyClass::Prev);
    }

    #[test]
    fn gamepad_hint_tab_steps_and_shift_tab_steps_back() {
        assert_eq!(classify_hint_key("tab", false), HintKeyClass::Next);
        assert_eq!(classify_hint_key("tab", true), HintKeyClass::Prev);
    }

    #[test]
    fn gamepad_hint_enter_commits_and_escape_cancels() {
        assert_eq!(classify_hint_key("return", false), HintKeyClass::Commit);
        assert_eq!(classify_hint_key("kp-enter", false), HintKeyClass::Commit);
        assert_eq!(classify_hint_key("iso-enter", false), HintKeyClass::Commit);
        assert_eq!(classify_hint_key("escape", false), HintKeyClass::Cancel);
    }

    #[test]
    fn gamepad_hint_letters_are_swallowed_never_typed() {
        // The whole point of the mode: no keypress may build a
        // filter prefix. Every hint-label character, Backspace
        // included, is inert.
        for c in crate::hints::HINT_CHARS.chars() {
            assert_eq!(
                classify_hint_key(&c.to_string(), false),
                HintKeyClass::Swallow,
                "letter {c:?} must be swallowed in gamepad hint mode"
            );
        }
        assert_eq!(classify_hint_key("backspace", false), HintKeyClass::Swallow);
        assert_eq!(classify_hint_key("z", false), HintKeyClass::Swallow);
        assert_eq!(classify_hint_key("f5", false), HintKeyClass::Swallow);
        assert_eq!(classify_hint_key("shift_l", false), HintKeyClass::Swallow);
    }
}
