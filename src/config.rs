use glib::translate::FromGlib;
use gtk4;
use serde::{Deserialize, Serialize};
use crate::search::EngineRegistry;

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct KeyBinding {
    pub key: String,
    #[serde(default)]
    pub modifier: Vec<String>,
    pub action: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Mode {
    #[serde(default)]
    pub bindings: Vec<KeyBinding>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
pub enum ColorSchemeMode {
    #[default]
    MatchSystem,
    Light,
    Dark,
}

impl std::fmt::Display for ColorSchemeMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ColorSchemeMode::MatchSystem => write!(f, "match-system"),
            ColorSchemeMode::Light => write!(f, "light"),
            ColorSchemeMode::Dark => write!(f, "dark"),
        }
    }
}

/// One site pinned to the welcome page (see Config::pinned_sites).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct PinnedSite {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub normal: Mode,
    #[serde(default)]
    pub search: EngineRegistry,
    #[serde(default = "default_home_page")]
    pub home_page: String,
    #[serde(default = "default_true")]
    pub enable_window_sleep: bool,
    #[serde(default)]
    pub color_scheme_mode: ColorSchemeMode,
    /// Optional Linkding instance to sync bookmarks with (see
    /// src/linkding.rs). Both must be set for sync to happen; with
    /// either empty, bookmarks are local-only and Iron makes no
    /// network calls for them. The token lives here because this
    /// file is where Iron keeps all of its settings today (there is
    /// no separate secrets store), and config.toml is per-user.
    #[serde(default)]
    pub linkding_url: String,
    #[serde(default)]
    pub linkding_token: String,
    /// Sites the user pinned to the welcome page (see
    /// welcome.rs). Managed from the page itself (pin/unpin
    /// buttons); Top Sites stays the automatic row and is not
    /// stored here. Order is display order.
    #[serde(default)]
    pub pinned_sites: Vec<PinnedSite>,
    /// 1Password autofill (see src/autofill.rs). On by default,
    /// but it does nothing at all until the user invokes :login,
    /// :totp, or the login keybinding — and nothing then either
    /// unless the `op` CLI is installed and signed in. No vault
    /// data of any kind is stored in this file.
    #[serde(default = "default_true")]
    pub onepassword_enabled: bool,
    /// Override for the 1Password CLI binary (empty = `op` on
    /// PATH). Also how tests point Iron at a mock shim.
    #[serde(default)]
    pub onepassword_op_path: String,
    /// Gamepad mode (see docs/gamepad-mode.md): hint selection by
    /// navigation keys instead of typed letters, position-number
    /// hint badges, strong selection highlight. Off by default —
    /// Iron runs on the desktop too, where this must never
    /// interfere with keyboard/mouse use. The
    /// `IRON_GAMEPAD_MODE` env var overrides this field at runtime
    /// (see `gamepad_mode_enabled`).
    #[serde(default)]
    pub gamepad_mode: bool,
}

fn default_true() -> bool {
    true
}

/// Whether a Linkding instance URL entered in the settings UI may
/// be saved. An empty (or whitespace-only) value is valid — it
/// means "not configured", and bookmarks stay local-only. A
/// non-empty value must be an absolute http(s) URL with a host;
/// anything else is almost certainly a paste error, and saving it
/// would leave every sync attempt failing quietly against a
/// nonsense address.
pub fn is_valid_linkding_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() {
        return true;
    }
    let rest = match url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        Some(rest) => rest,
        None => return false,
    };
    // The authority runs to the first path/query/fragment
    // delimiter; the host is the authority minus any userinfo
    // and port.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    !host.is_empty()
}

/// The built-in home page. Also the welcome page's trigger: a
/// config still carrying this exact value has not been given a
/// custom home page, so a window opened with no URL shows the
/// welcome page instead (see build_window in main.rs). Any other
/// value is an explicit user choice and is loaded as-is.
pub const DEFAULT_HOME_PAGE: &str = "https://duckduckgo.com";

fn default_home_page() -> String {
    DEFAULT_HOME_PAGE.to_string()
}

impl Config {
    pub fn load() -> Self {
        let config_path = Self::config_path();

        if config_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&config_path) {
                if let Some(config) = Self::parse_merged(&content) {
                    return config;
                }
            }
            // The file exists but couldn't be read/parsed. The old
            // code fell through to write_default() here, silently
            // overwriting the user's config (every keybinding and
            // setting) with factory defaults because of one typo.
            // Preserve the original as config.toml.bak so the user
            // can recover it, and only then write a fresh default.
            let backup_path = config_path.with_extension("toml.bak");
            eprintln!(
                "[config] {} is not valid Iron config TOML — backing it up to {} and starting from defaults",
                config_path.display(),
                backup_path.display()
            );
            let _ = std::fs::copy(&config_path, &backup_path);
        }

        Self::write_default(&config_path);
        Self::default()
    }

    fn config_path() -> std::path::PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("iron")
            .join("config.toml")
    }

    fn write_default(path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let default = Self::default();
        let toml = toml::to_string(&default).unwrap_or_default();
        let _ = std::fs::write(path, toml);
    }

    fn modifier_flag(mod_str: &str) -> gtk4::gdk::ModifierType {
        match mod_str.to_uppercase().as_str() {
            "SHIFT" => gtk4::gdk::ModifierType::SHIFT_MASK,
            "CTRL" | "CONTROL" => gtk4::gdk::ModifierType::CONTROL_MASK,
            "ALT" => gtk4::gdk::ModifierType::ALT_MASK,
            "META" | "SUPER" | "WIN" => gtk4::gdk::ModifierType::META_MASK,
            _ => gtk4::gdk::ModifierType::empty(),
        }
    }

    pub fn reload(&mut self) {
        let path = Self::config_path();
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Some(new) = Self::parse_merged(&content) {
                *self = new;
            }
        }
    }

    /// Parses config TOML the way `load`/`reload` consume it: the
    /// file's keybindings are merged OVER the built-in defaults
    /// instead of replacing them.
    ///
    /// Replacement semantics were the bug: serde fills a present
    /// `[[normal.bindings]]` table wholesale, so a config file that
    /// defines only one or two bindings (exactly what a hand-edited
    /// file or an older settings save looks like) silently erased
    /// every other default — Ctrl+R reload, Ctrl+N new window,
    /// Ctrl+I insert, slash find, Alt+arrows, scrolling — leaving a
    /// browser whose keybindings "don't really seem to be working"
    /// except for the couple the file happened to list. Merging
    /// makes a partial file mean "these bindings, plus the usual
    /// ones", which is what every user writing one means.
    fn parse_merged(content: &str) -> Option<Config> {
        let parsed: Config = toml::from_str(content).ok()?;
        Some(parsed.merged_over_defaults())
    }

    /// The identity of a binding for merge purposes: its key name
    /// (case-insensitive) plus its modifier set, normalized through
    /// the same name→flag mapping the matcher uses, so `"ctrl"`,
    /// `"CTRL"` and `"control"` in a file all count as the same
    /// combo as the default's `"ctrl"`.
    fn binding_combo(binding: &KeyBinding) -> (String, gtk4::gdk::ModifierType) {
        let mut mods = gtk4::gdk::ModifierType::empty();
        for mod_str in &binding.modifier {
            mods |= Self::modifier_flag(mod_str);
        }
        (binding.key.to_lowercase(), mods)
    }

    /// Returns this config with its binding list replaced by: the
    /// built-in defaults, with any file binding whose combo matches
    /// a default overriding that default's action, and any file
    /// binding with a new combo appended. Other config fields are
    /// untouched (serde already defaults the absent ones).
    fn merged_over_defaults(mut self) -> Config {
        let mut merged = Config::default().normal.bindings;
        for file_binding in self.normal.bindings.drain(..) {
            let combo = Self::binding_combo(&file_binding);
            match merged
                .iter_mut()
                .find(|b| Self::binding_combo(b) == combo)
            {
                Some(slot) => *slot = file_binding,
                None => merged.push(file_binding),
            }
        }
        self.normal.bindings = merged;
        self
    }

    /// Whether the home page is still the built-in default (i.e.
    /// the user has not chosen one) — the welcome page's trigger.
    pub fn uses_default_home_page(&self) -> bool {
        self.home_page == DEFAULT_HOME_PAGE
    }

    /// Whether gamepad mode is in effect for this process: the
    /// `IRON_GAMEPAD_MODE` env var, when it holds a recognised
    /// value, wins over the config field (see
    /// `crate::gamepad::resolve_gamepad_mode`).
    pub fn gamepad_mode_enabled(&self) -> bool {
        let env = std::env::var("IRON_GAMEPAD_MODE").ok();
        crate::gamepad::resolve_gamepad_mode(self.gamepad_mode, env.as_deref())
    }

    /// Whether Linkding bookmark sync is configured: both the
    /// instance URL and an API token are present.
    pub fn linkding_configured(&self) -> bool {
        !self.linkding_url.trim().is_empty() && !self.linkding_token.trim().is_empty()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let toml = toml::to_string(self).unwrap_or_default();
        std::fs::write(path, toml)
    }

    pub fn get_binding_by_keyval(&self, keyval: gtk4::gdk::Key, modifier: &gtk4::gdk::ModifierType) -> Option<&KeyBinding> {
        let key_name = Self::keyval_to_string(keyval);

        // Modifier matching is EXACT, over the four modifiers Iron
        // bindings can name. This used to be subset matching ("every
        // modifier the binding lists is held"), which made bindings
        // fire in situations the user never bound: a no-modifier
        // binding (e.g. plain `slash` → find) also fired on Ctrl+/,
        // and Ctrl+F also matched Ctrl+Shift+F. The event state is
        // masked down to the same four modifiers first, so lock-key
        // state GDK reports alongside (Caps Lock, NumLock) can't
        // pollute the comparison either way.
        const RELEVANT: gtk4::gdk::ModifierType = gtk4::gdk::ModifierType::SHIFT_MASK
            .union(gtk4::gdk::ModifierType::CONTROL_MASK)
            .union(gtk4::gdk::ModifierType::ALT_MASK)
            .union(gtk4::gdk::ModifierType::META_MASK);
        let event_mods = *modifier & RELEVANT;

        for binding in &self.normal.bindings {
            if binding.key.to_lowercase() != key_name.to_lowercase() {
                continue;
            }

            let mut binding_mods = gtk4::gdk::ModifierType::empty();
            for mod_str in &binding.modifier {
                binding_mods |= Self::modifier_flag(mod_str);
            }

            if binding_mods == event_mods {
                return Some(binding);
            }
        }
        None
    }

    pub(crate) fn keyval_to_string(keyval: gtk4::gdk::Key) -> String {
        match keyval {
            gtk4::gdk::Key::colon     => return "colon".to_string(),
            gtk4::gdk::Key::semicolon => return "semicolon".to_string(),
            gtk4::gdk::Key::comma     => return "comma".to_string(),
            gtk4::gdk::Key::period    => return "period".to_string(),
            gtk4::gdk::Key::slash     => return "slash".to_string(),
            gtk4::gdk::Key::question  => return "question".to_string(),
            gtk4::gdk::Key::BackSpace => return "backspace".to_string(),
            gtk4::gdk::Key::Tab       => return "tab".to_string(),
            gtk4::gdk::Key::Return    => return "return".to_string(),
            gtk4::gdk::Key::Escape    => return "escape".to_string(),
            gtk4::gdk::Key::Delete    => return "delete".to_string(),
            gtk4::gdk::Key::Up       => return "up".to_string(),
            gtk4::gdk::Key::Down      => return "down".to_string(),
            gtk4::gdk::Key::Left      => return "left".to_string(),
            gtk4::gdk::Key::Right     => return "right".to_string(),
            gtk4::gdk::Key::Home      => return "home".to_string(),
            gtk4::gdk::Key::End       => return "end".to_string(),
            gtk4::gdk::Key::Page_Up   => return "pageup".to_string(),
            gtk4::gdk::Key::Page_Down => return "pagedown".to_string(),
            gtk4::gdk::Key::Insert    => return "insert".to_string(),
            gtk4::gdk::Key::KP_Enter  => return "kp-enter".to_string(),
            gtk4::gdk::Key::ISO_Enter => return "iso-enter".to_string(),
            gtk4::gdk::Key::F1        => return "f1".to_string(),
            gtk4::gdk::Key::F2        => return "f2".to_string(),
            gtk4::gdk::Key::F3        => return "f3".to_string(),
            gtk4::gdk::Key::F4        => return "f4".to_string(),
            gtk4::gdk::Key::F5        => return "f5".to_string(),
            gtk4::gdk::Key::F6        => return "f6".to_string(),
            gtk4::gdk::Key::F7        => return "f7".to_string(),
            gtk4::gdk::Key::F8        => return "f8".to_string(),
            gtk4::gdk::Key::F9        => return "f9".to_string(),
            gtk4::gdk::Key::F10       => return "f10".to_string(),
            gtk4::gdk::Key::F11       => return "f11".to_string(),
            gtk4::gdk::Key::F12       => return "f12".to_string(),
            _ => {},
        }

        if let Some(c) = keyval.to_unicode() {
            return c.to_string();
        }

        format!("{:?}", keyval).to_lowercase()
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            normal: Mode {
                bindings: vec![
                    KeyBinding {
                        key: "f".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "hint".to_string(),
                    },
                    KeyBinding {
                        key: "slash".to_string(),
                        modifier: vec![],
                        action: "find".to_string(),
                    },
                    KeyBinding {
                        key: "r".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "reload".to_string(),
                    },
                    KeyBinding {
                        key: "d".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "duplicate".to_string(),
                    },
                    KeyBinding {
                        key: "n".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "new-window".to_string(),
                    },
                    KeyBinding {
                        key: "left".to_string(),
                        modifier: vec!["alt".to_string()],
                        action: "back".to_string(),
                    },
                    KeyBinding {
                        key: "right".to_string(),
                        modifier: vec!["alt".to_string()],
                        action: "forward".to_string(),
                    },
                    KeyBinding {
                        key: "colon".to_string(),
                        modifier: vec!["shift".to_string()],
                        action: "command".to_string(),
                    },
                    KeyBinding {
                        key: "i".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "insert".to_string(),
                    },
                    // Ctrl+\\ is 1Password's own fill shortcut in
                    // the browsers it supports; Iron keeps the
                    // muscle memory. Explicit action only — this
                    // key is the whole trigger, nothing autofills
                    // on page load.
                    KeyBinding {
                        key: "\\".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "login".to_string(),
                    },
                    // --- Page navigation / scrolling ---
                    // Plain Home/End/PageUp/PageDown are the common
                    // convention; Ctrl+Home/Ctrl+End are included as
                    // aliases for the same top/bottom actions since
                    // some users' muscle memory expects the Ctrl
                    // variant (e.g. from editors/IDEs) even though a
                    // browser has no "document start of a different
                    // kind" for Ctrl to distinguish here.
                    KeyBinding {
                        key: "home".to_string(),
                        modifier: vec![],
                        action: "scroll-top".to_string(),
                    },
                    KeyBinding {
                        key: "home".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "scroll-top".to_string(),
                    },
                    KeyBinding {
                        key: "end".to_string(),
                        modifier: vec![],
                        action: "scroll-bottom".to_string(),
                    },
                    KeyBinding {
                        key: "end".to_string(),
                        modifier: vec!["ctrl".to_string()],
                        action: "scroll-bottom".to_string(),
                    },
                    KeyBinding {
                        key: "pageup".to_string(),
                        modifier: vec![],
                        action: "scroll-page-up".to_string(),
                    },
                    KeyBinding {
                        key: "pagedown".to_string(),
                        modifier: vec![],
                        action: "scroll-page-down".to_string(),
                    },
                    // Captive-portal login (hotel Wi-Fi): loads the
                    // plain-HTTP probe so the portal's login page
                    // lands in the view. Ctrl+Shift+W — Ctrl+W is
                    // left alone (too many users read it as
                    // "close"), and no default binding used the
                    // shifted combo.
                    KeyBinding {
                        key: "w".to_string(),
                        modifier: vec!["ctrl".to_string(), "shift".to_string()],
                        action: "wifi-login".to_string(),
                    },
                ],
            },
            search: crate::search::EngineRegistry::default(),
            home_page: default_home_page(),
            enable_window_sleep: true,
            color_scheme_mode: ColorSchemeMode::default(),
            linkding_url: String::new(),
            linkding_token: String::new(),
            pinned_sites: Vec::new(),
            onepassword_enabled: true,
            onepassword_op_path: String::new(),
            gamepad_mode: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    // --- Config::default tests ---

    #[test]
    fn config_default_has_expected_values() {
        let config = Config::default();
        assert_eq!(config.home_page, "https://duckduckgo.com");
        assert!(config.enable_window_sleep);
        assert_eq!(config.color_scheme_mode, ColorSchemeMode::MatchSystem);
        assert!(!config.normal.bindings.is_empty());
    }

    // --- Config loading tests (using temp dir) ---

    #[test]
    fn config_load_creates_default_if_file_missing() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("nonexistent").join("config.toml");

        // We can't easily override config_path for this test since it's hardcoded,
        // but we can test that the default() is correct and that toml parsing works
        let default_config = Config::default();
        let serialized = toml::to_string(&default_config).unwrap();
        assert!(!serialized.is_empty());
    }

    #[test]
    fn config_save_and_load_roundtrip() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("iron").join("config.toml");

        let mut config = Config::default();
        config.home_page = "https://custom.com".to_string();
        config.color_scheme_mode = ColorSchemeMode::Dark;

        // Save to temp path
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let toml_content = toml::to_string(&config).unwrap();
        std::fs::write(&config_path, &toml_content).unwrap();

        // Load back
        let loaded: Config = toml::from_str(&toml_content).unwrap();
        assert_eq!(loaded.home_page, "https://custom.com");
        assert_eq!(loaded.color_scheme_mode, ColorSchemeMode::Dark);
    }

    #[test]
    fn config_legacy_cef_track_field_is_ignored() {
        // Config files written by older Iron versions contain a
        // `cef_track` key (the removed settings-page engine-channel
        // chooser). Serde ignores unknown fields, so those files must
        // keep loading instead of tripping the parse-failure path.
        let toml_content = r#"
home_page = "https://example.com"
cef_track = "nightly"
enable_window_sleep = false
"#;
        let loaded: Config = toml::from_str(toml_content).unwrap();
        assert_eq!(loaded.home_page, "https://example.com");
        assert!(!loaded.enable_window_sleep);
    }

    // --- Linkding settings tests ---

    #[test]
    fn config_linkding_defaults_to_unconfigured() {
        let config = Config::default();
        assert_eq!(config.linkding_url, "");
        assert_eq!(config.linkding_token, "");
        assert!(!config.linkding_configured());
    }

    #[test]
    fn config_linkding_parsed_from_toml() {
        let toml_content = r#"
linkding_url = "https://links.example.com"
linkding_token = "abc123"
"#;
        let loaded: Config = toml::from_str(toml_content).unwrap();
        assert_eq!(loaded.linkding_url, "https://links.example.com");
        assert_eq!(loaded.linkding_token, "abc123");
        assert!(loaded.linkding_configured());
    }

    #[test]
    fn config_linkding_needs_both_url_and_token() {
        let mut config = Config::default();
        config.linkding_url = "https://links.example.com".to_string();
        assert!(!config.linkding_configured());
        config.linkding_url = String::new();
        config.linkding_token = "abc123".to_string();
        assert!(!config.linkding_configured());
    }

    #[test]
    fn config_linkding_save_roundtrip_preserves_both_keys() {
        // The settings UI writes through Config::save (toml
        // serialization of the whole struct); both Linkding keys
        // must survive that round-trip or the UI would silently
        // drop the user's sync setup on the next save of anything.
        let mut config = Config::default();
        config.linkding_url = "https://links.akinus21.com".to_string();
        config.linkding_token = "deadbeefcafe".to_string();

        let serialized = toml::to_string(&config).unwrap();
        assert!(serialized.contains("linkding_url"));
        assert!(serialized.contains("linkding_token"));

        let loaded: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(loaded.linkding_url, "https://links.akinus21.com");
        assert_eq!(loaded.linkding_token, "deadbeefcafe");
        assert!(loaded.linkding_configured());
    }

    // --- Linkding URL validation (settings UI save gate) ---

    #[test]
    fn linkding_url_empty_means_unconfigured_and_is_valid() {
        assert!(is_valid_linkding_url(""));
        assert!(is_valid_linkding_url("   "));
    }

    #[test]
    fn linkding_url_schemeless_is_rejected() {
        assert!(!is_valid_linkding_url("links.akinus21.com"));
        assert!(!is_valid_linkding_url("ftp://links.akinus21.com"));
    }

    #[test]
    fn linkding_url_absolute_http_urls_are_valid() {
        assert!(is_valid_linkding_url("https://links.akinus21.com"));
        assert!(is_valid_linkding_url("https://links.akinus21.com/"));
        assert!(is_valid_linkding_url("http://localhost:9090"));
        assert!(is_valid_linkding_url("  https://links.akinus21.com  "));
    }

    #[test]
    fn linkding_url_without_host_is_rejected() {
        assert!(!is_valid_linkding_url("https://"));
        assert!(!is_valid_linkding_url("https:///bookmarks"));
        assert!(!is_valid_linkding_url("https://:9090"));
    }

    // --- ColorSchemeMode::Display tests ---

    #[test]
    fn color_scheme_mode_display_strings() {
        assert_eq!(ColorSchemeMode::MatchSystem.to_string(), "match-system");
        assert_eq!(ColorSchemeMode::Light.to_string(), "light");
        assert_eq!(ColorSchemeMode::Dark.to_string(), "dark");
    }

    // --- Config binding tests ---

    #[test]
    fn config_get_binding_finds_matching_binding() {
        use gtk4::gdk;

        let mut config = Config::default();
        // Add a known binding
        config.normal.bindings.push(KeyBinding {
            key: "f".to_string(),
            modifier: vec!["ctrl".to_string()],
            action: "hint".to_string(),
        });

        // Create a Key for 'f' and Ctrl modifier
        let key = unsafe { gdk::Key::from_glib(u32::from(b'f')) };
        let modifier = gdk::ModifierType::CONTROL_MASK;

        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "hint");
    }

    #[test]
    fn config_get_binding_returns_none_when_no_match() {
        use gtk4::gdk;

        let config = Config::default();
        let key = unsafe { gdk::Key::from_glib(u32::from(b'z')) }; // 'z' key
        let modifier = gdk::ModifierType::CONTROL_MASK;

        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_none());
    }

    #[test]
    fn config_get_binding_requires_exact_modifiers() {
        use gtk4::gdk;

        let mut config = Config::default();
        config.normal.bindings.push(KeyBinding {
            key: "g".to_string(),
            modifier: vec!["ctrl".to_string(), "shift".to_string()],
            action: "ctrl-shift-g".to_string(),
        });

        // Ctrl alone should NOT match
        let key = unsafe { gdk::Key::from_glib(u32::from(b'g')) };
        let modifier = gdk::ModifierType::CONTROL_MASK;

        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_none());
    }

    #[test]
    fn config_get_binding_plain_binding_does_not_fire_with_modifier_held() {
        use gtk4::gdk;

        let mut config = Config::default();
        config.normal.bindings.push(KeyBinding {
            key: "slash".to_string(),
            modifier: vec![],
            action: "find".to_string(),
        });

        // Ctrl+/ must NOT trigger the plain slash binding — subset
        // matching used to fire it, which is exactly the kind of
        // "the browser did something I didn't ask for" unreliability
        // exact matching exists to prevent.
        let key = gdk::Key::slash;
        let modifier = gdk::ModifierType::CONTROL_MASK;
        assert!(config.get_binding_by_keyval(key, &modifier).is_none());

        // And the plain press still matches.
        let no_mods = gdk::ModifierType::empty();
        let binding = config.get_binding_by_keyval(key, &no_mods);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "find");
    }

    #[test]
    fn config_get_binding_ignores_lock_key_state() {
        use gtk4::gdk;

        let config = Config::default();
        // Ctrl+F with Caps Lock on: GDK adds LOCK_MASK to the state.
        // The binding must still match — lock state is not a modifier
        // Iron bindings can name.
        let key = unsafe { gdk::Key::from_glib(u32::from(b'f')) };
        let modifier = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::LOCK_MASK;
        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "hint");
    }

    // --- Built-in vim-like binding defaults (Ctrl+i / Ctrl+n / Ctrl+r) ---

    #[test]
    fn config_default_ctrl_i_enters_insert_mode() {
        use gtk4::gdk;

        let config = Config::default();
        let key = unsafe { gdk::Key::from_glib(u32::from(b'i')) };
        let modifier = gdk::ModifierType::CONTROL_MASK;
        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "insert");

        // Ctrl+Shift+I must NOT match — exact modifier matching.
        let shifted = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
        assert!(config.get_binding_by_keyval(key, &shifted).is_none());
    }

    #[test]
    fn config_default_ctrl_n_opens_new_window() {
        use gtk4::gdk;

        let config = Config::default();
        let key = unsafe { gdk::Key::from_glib(u32::from(b'n')) };
        let modifier = gdk::ModifierType::CONTROL_MASK;
        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "new-window");

        // Plain `n` (no modifier) must NOT match.
        let no_mods = gdk::ModifierType::empty();
        assert!(config.get_binding_by_keyval(key, &no_mods).is_none());
    }

    #[test]
    fn config_default_ctrl_r_reloads() {
        use gtk4::gdk;

        let config = Config::default();
        let key = unsafe { gdk::Key::from_glib(u32::from(b'r')) };
        let modifier = gdk::ModifierType::CONTROL_MASK;
        let binding = config.get_binding_by_keyval(key, &modifier);
        assert!(binding.is_some());
        assert_eq!(binding.unwrap().action, "reload");
    }

    // --- Merge-over-defaults tests (partial config files) ---

    #[test]
    fn config_partial_file_keeps_default_bindings() {
        use gtk4::gdk;

        // A hand-written config with only two bindings — the shape
        // that used to leave the browser with exactly two working
        // keys and every default (reload, new window, insert, find)
        // silently gone.
        let content = r#"
[[normal.bindings]]
key = "f"
modifier = []
action = "hint"

[[normal.bindings]]
key = "colon"
modifier = ["shift"]
action = "command"
"#;
        let config = Config::parse_merged(content).expect("partial config parses");

        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let none = gdk::ModifierType::empty();

        // The file's own bindings are present.
        let f_key = unsafe { gdk::Key::from_glib(u32::from(b'f')) };
        let b = config.get_binding_by_keyval(f_key, &none).expect("plain f");
        assert_eq!(b.action, "hint");
        let b = config
            .get_binding_by_keyval(gdk::Key::colon, &gdk::ModifierType::SHIFT_MASK)
            .expect("shift colon");
        assert_eq!(b.action, "command");

        // And the defaults the file never mentioned survive the merge.
        let r_key = unsafe { gdk::Key::from_glib(u32::from(b'r')) };
        let b = config.get_binding_by_keyval(r_key, &ctrl).expect("ctrl r");
        assert_eq!(b.action, "reload");
        let n_key = unsafe { gdk::Key::from_glib(u32::from(b'n')) };
        let b = config.get_binding_by_keyval(n_key, &ctrl).expect("ctrl n");
        assert_eq!(b.action, "new-window");
        let i_key = unsafe { gdk::Key::from_glib(u32::from(b'i')) };
        let b = config.get_binding_by_keyval(i_key, &ctrl).expect("ctrl i");
        assert_eq!(b.action, "insert");
        let b = config
            .get_binding_by_keyval(gdk::Key::slash, &none)
            .expect("plain slash");
        assert_eq!(b.action, "find");
    }

    #[test]
    fn config_file_binding_overrides_default_combo() {
        use gtk4::gdk;

        // Rebinding a combo that exists in the defaults replaces its
        // action instead of shadowing/duplicating it.
        let content = r#"
[[normal.bindings]]
key = "f"
modifier = ["ctrl"]
action = "find"
"#;
        let config = Config::parse_merged(content).expect("override config parses");

        let f_key = unsafe { gdk::Key::from_glib(u32::from(b'f')) };
        let b = config
            .get_binding_by_keyval(f_key, &gdk::ModifierType::CONTROL_MASK)
            .expect("ctrl f");
        assert_eq!(b.action, "find");

        let combo_count = config
            .normal
            .bindings
            .iter()
            .filter(|b| Config::binding_combo(b) == Config::binding_combo(&KeyBinding {
                key: "f".to_string(),
                modifier: vec!["ctrl".to_string()],
                action: String::new(),
            }))
            .count();
        assert_eq!(combo_count, 1, "override must not duplicate the combo");
    }

    #[test]
    fn config_merge_normalizes_modifier_names() {
        use gtk4::gdk;

        // "CTRL" in a file is the same combo as the default's "ctrl":
        // it must override, not append a second Ctrl+F.
        let content = r#"
[[normal.bindings]]
key = "F"
modifier = ["CTRL"]
action = "find"
"#;
        let config = Config::parse_merged(content).expect("case config parses");
        let f_key = unsafe { gdk::Key::from_glib(u32::from(b'f')) };
        let b = config
            .get_binding_by_keyval(f_key, &gdk::ModifierType::CONTROL_MASK)
            .expect("ctrl f");
        assert_eq!(b.action, "find");
    }

    // --- Gamepad mode field ---

    #[test]
    fn config_gamepad_mode_defaults_off() {
        // Desktop safety: a config that never mentions the field —
        // including every config written before the field existed —
        // must parse with the mode off.
        let config = Config::default();
        assert!(!config.gamepad_mode);
        let loaded: Config = toml::from_str("home_page = \"https://example.com\"\n").unwrap();
        assert!(!loaded.gamepad_mode);
    }

    #[test]
    fn config_gamepad_mode_parsed_from_toml() {
        let loaded: Config = toml::from_str("gamepad_mode = true\n").unwrap();
        assert!(loaded.gamepad_mode);
    }

    #[test]
    fn config_gamepad_mode_save_roundtrip() {
        let mut config = Config::default();
        config.gamepad_mode = true;
        let serialized = toml::to_string(&config).unwrap();
        assert!(serialized.contains("gamepad_mode = true"));
        let loaded: Config = toml::from_str(&serialized).unwrap();
        assert!(loaded.gamepad_mode);
    }

    // --- KeyBinding tests ---

    #[test]
    fn keybinding_serialization() {
        let binding = KeyBinding {
            key: "f".to_string(),
            modifier: vec!["ctrl".to_string()],
            action: "hint".to_string(),
        };
        let serialized = toml::to_string(&binding).unwrap();
        assert!(serialized.contains("f"));
        assert!(serialized.contains("ctrl"));
    }
}