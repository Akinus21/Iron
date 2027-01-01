pub enum Command {
    Open(String),
    NewWindowOpen(String),
    Back,
    Forward,
    Reload,
    Duplicate,
    CopyAddress,
    Downloads,
    Settings,
    SetDefaultBrowser,
    CacStatus,
    SearchAdd(String, String),
    SearchDel(String),
    Search(String),
    Find(String),
    ClearSiteData,
    ClearCookies,
    History,
    ClearHistory,
    DeleteHistory(String),
    /// Bookmark the given URL, or the current page when `None`
    /// (same convention as `OpenChromium`).
    BookmarkAdd(Option<String>),
    BookmarkDel(String),
    Bookmarks,
    ReloadTheme,
    Recolor,
    RecolorReload,
    CompatAdd(String),
    CompatDel(String),
    CompatList,
    OpenExternal(String),
    ChromiumAdd(String),
    ChromiumDel(String),
    ChromiumList,
    OpenChromium(Option<String>),
    /// Start a captive-portal login (hotel Wi-Fi): load the
    /// plain-HTTP probe so the portal's login page lands in the
    /// view (see portal.rs).
    WifiLogin,
    /// Hand the current page to Ingot, the web-app manager, to
    /// install it as a web app (see webapp.rs). Iron only hands
    /// off; Ingot owns creation and management.
    InstallApp,
    /// Pick a 1Password login and fill this page (explicit action
    /// only; see autofill.rs). Optional text pre-filters nothing
    /// today — the picker opens with the current site first.
    Login,
    /// Same picker, one-time code only.
    Totp,
}

/// Commands that accept a URL as their first argument.
pub const URL_COMMANDS: [&str; 6] = ["open", "o", "new-window-open", "nwo", "open-external", "oe"];

/// Check whether a command name is one that expects a URL argument.
pub fn is_url_command(cmd: &str) -> bool {
    URL_COMMANDS.contains(&cmd)
}

pub struct CommandInput {
    pub raw: String,
}

impl CommandInput {
    pub fn new(raw: &str) -> Self {
        let trimmed = raw.trim();
        // The palette is opened with `:` and the commands are
        // documented vim-style (`:settings`, `:open …`), so users
        // reflexively type the leading colon into the entry too.
        // Without stripping it, `:settings` never matched any command
        // and the palette just closed with no feedback. Strip one
        // leading colon so both forms work.
        let stripped = trimmed.strip_prefix(':').unwrap_or(trimmed);
        CommandInput {
            raw: stripped.trim().to_string(),
        }
    }

    pub fn parse(&self) -> Option<Command> {
        if self.raw.is_empty() {
            return None;
        }

        // search commands need special handling for multi-word queries
        if self.raw.starts_with("search-add ") || self.raw == "search-add" {
            return Self::parse_search_add(&self.raw);
        }
        if self.raw.starts_with("search-del ") || self.raw == "search-del" {
            return Self::parse_search_del(&self.raw);
        }
        if self.raw.starts_with("search ") || self.raw == "search" {
            return Self::parse_search(&self.raw);
        }
        if self.raw.starts_with("find ") || self.raw == "find" {
            return Self::parse_find(&self.raw);
        }

        let (cmd, rest) = self.raw.split_once(' ').unwrap_or((&self.raw[..], ""));
        let rest = rest.trim();

        match cmd {
            "open" | "o" => {
                if rest.is_empty() {
                    None
                } else {
                    // The argument goes to open_resolve RAW.
                    // This arm used to pre-wrap it in https://,
                    // which destroyed the resolver's input: a
                    // multi-word phrase arrived as the literal
                    // URL "https://how do magnets work" (passed
                    // through by rule 1, failed with "The URL
                    // can't be shown"), a bare word could never
                    // reach the history rule, and the resolver
                    // could not tell a typed host from a typed
                    // URL — the distinction the DNS search
                    // fallback keys on. resolve_open owns all
                    // of that classification now.
                    Some(Command::Open(rest.to_string()))
                }
            }
            "new-window-open" | "nwo" => {
                if rest.is_empty() {
                    None
                } else {
                    let url = if rest.starts_with("http") {
                        rest.to_string()
                    } else {
                        format!("https://{}", rest)
                    };
                    Some(Command::NewWindowOpen(url))
                }
            }
            "back" | "b" => Some(Command::Back),
            "forward" | "f" => Some(Command::Forward),
            "reload" | "r" => Some(Command::Reload),
            "duplicate" | "dup" => Some(Command::Duplicate),
            "copy-address" | "cpa" => Some(Command::CopyAddress),
            "settings" | "set" => Some(Command::Settings),
            "default-browser" | "db" => Some(Command::SetDefaultBrowser),
            "cac-status" | "cac" => Some(Command::CacStatus),
            "downloads" | "dl" => Some(Command::Downloads),
            "clear-site-data" | "csd" => Some(Command::ClearSiteData),
            "clear-cookies" | "cc" => Some(Command::ClearCookies),
            "history" | "hist" => Some(Command::History),
            "clear-history" | "ch" => Some(Command::ClearHistory),
            "delete-history" | "dh" => Some(Command::DeleteHistory(rest.to_string())),
            "bookmark-add" | "ba" => {
                if rest.is_empty() {
                    Some(Command::BookmarkAdd(None))
                } else {
                    let url = if rest.starts_with("http") {
                        rest.to_string()
                    } else {
                        format!("https://{}", rest)
                    };
                    Some(Command::BookmarkAdd(Some(url)))
                }
            }
            "bookmark-del" | "bd" => {
                if rest.is_empty() {
                    None
                } else {
                    Some(Command::BookmarkDel(rest.to_string()))
                }
            }
            "bookmarks" | "bm" => Some(Command::Bookmarks),
            "wifi-login" | "wifi" => Some(Command::WifiLogin),
            "install-app" | "ia" => Some(Command::InstallApp),
            "login" | "fill" | "1p" => Some(Command::Login),
            "totp" | "otp" => Some(Command::Totp),
            "reload-theme" | "rt" => Some(Command::ReloadTheme),
            "compat-add" | "ca" => {
                let after = self.raw.strip_prefix("compat-add").unwrap_or("").trim();
                if after.is_empty() {
                    None
                } else {
                    Some(Command::CompatAdd(after.to_string()))
                }
            }
            "compat-del" | "cd" => {
                let after = self.raw.strip_prefix("compat-del").unwrap_or("").trim();
                if after.is_empty() {
                    None
                } else {
                    Some(Command::CompatDel(after.to_string()))
                }
            }
            "compat-list" | "cl" => Some(Command::CompatList),
            "open-external" | "oe" => {
                if rest.is_empty() {
                    None
                } else {
                    Some(Command::OpenExternal(rest.to_string()))
                }
            }
            "chromium-add" | "cha" => {
                if rest.is_empty() {
                    None
                } else {
                    Some(Command::ChromiumAdd(rest.to_string()))
                }
            }
            "chromium-del" | "chd" => {
                if rest.is_empty() {
                    None
                } else {
                    Some(Command::ChromiumDel(rest.to_string()))
                }
            }
            "chromium-list" | "chl" => Some(Command::ChromiumList),
            "open-chromium" | "oc" => {
                if rest.is_empty() {
                    Some(Command::OpenChromium(None))
                } else {
                    let url = if rest.starts_with("http") {
                        rest.to_string()
                    } else {
                        format!("https://{}", rest)
                    };
                    Some(Command::OpenChromium(Some(url)))
                }
            }
            _ => None,
        }
    }

    fn parse_search_add(raw: &str) -> Option<Command> {
        let after = raw.strip_prefix("search-add")?.trim();
        let (name, template) = after.split_once(' ')?;
        Some(Command::SearchAdd(name.trim().to_string(), template.trim().to_string()))
    }

    fn parse_search_del(raw: &str) -> Option<Command> {
        let after = raw.strip_prefix("search-del")?.trim();
        if after.is_empty() {
            None
        } else {
            Some(Command::SearchDel(after.to_string()))
        }
    }

    fn parse_search(raw: &str) -> Option<Command> {
        let after = raw.strip_prefix("search")?.trim();
        if after.is_empty() {
            None
        } else {
            Some(Command::Search(after.to_string()))
        }
    }

    fn parse_find(raw: &str) -> Option<Command> {
        let after = raw.strip_prefix("find")?.trim();
        if after.is_empty() {
            None
        } else {
            Some(Command::Find(after.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- is_url_command tests ---

    #[test]
    fn is_url_command_returns_true_for_correct_commands() {
        assert!(is_url_command("open"));
        assert!(is_url_command("o"));
        assert!(is_url_command("new-window-open"));
        assert!(is_url_command("nwo"));
        assert!(is_url_command("open-external"));
        assert!(is_url_command("oe"));
    }

    #[test]
    fn is_url_command_returns_false_for_non_url_commands() {
        assert!(!is_url_command("back"));
        assert!(!is_url_command("forward"));
        assert!(!is_url_command("reload"));
        assert!(!is_url_command("search"));
        assert!(!is_url_command("find"));
        assert!(!is_url_command("settings"));
    }

    // --- CommandInput::new tests ---

    #[test]
    fn command_input_new_trims_whitespace() {
        let input = CommandInput::new("  open https://example.com  ");
        assert_eq!(input.raw, "open https://example.com");
    }

    // --- parse: open command tests ---

    #[test]
    fn parse_open_command_with_url() {
        let input = CommandInput::new("open https://example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Open(url)) if url == "https://example.com"));
    }

    #[test]
    fn parse_open_command_passes_the_argument_raw() {
        // No https:// pre-wrap: open_resolve classifies the
        // typed text itself (host, bare word, phrase).
        let input = CommandInput::new("open example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Open(url)) if url == "example.com"));
        let input = CommandInput::new("open how do magnets work");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Open(url)) if url == "how do magnets work"));
    }

    #[test]
    fn parse_o_alias_works() {
        let input = CommandInput::new("o example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Open(url)) if url == "example.com"));
    }

    // --- parse: navigation commands ---

    #[test]
    fn parse_back_command() {
        let input = CommandInput::new("back");
        assert!(matches!(input.parse(), Some(Command::Back)));
    }

    #[test]
    fn parse_forward_command() {
        let input = CommandInput::new("forward");
        assert!(matches!(input.parse(), Some(Command::Forward)));
    }

    #[test]
    fn parse_reload_command() {
        let input = CommandInput::new("reload");
        assert!(matches!(input.parse(), Some(Command::Reload)));
    }

    #[test]
    fn parse_duplicate_command() {
        let input = CommandInput::new("duplicate");
        assert!(matches!(input.parse(), Some(Command::Duplicate)));
    }

    #[test]
    fn parse_copy_address_command() {
        let input = CommandInput::new("copy-address");
        assert!(matches!(input.parse(), Some(Command::CopyAddress)));
    }

    // --- parse: search and find commands ---

    #[test]
    fn parse_find_command_with_query() {
        let input = CommandInput::new("find my search term");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Find(q)) if q == "my search term"));
    }

    #[test]
    fn parse_search_command_with_query() {
        let input = CommandInput::new("search my search term");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Search(q)) if q == "my search term"));
    }

    // --- parse: search-add/search-del commands ---

    #[test]
    fn parse_search_add_command() {
        let input = CommandInput::new("search-add myengine https://myengine.com/?q={}");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::SearchAdd(name, tmpl))
            if name == "myengine" && tmpl == "https://myengine.com/?q={}"));
    }

    #[test]
    fn parse_search_del_command() {
        let input = CommandInput::new("search-del myengine");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::SearchDel(name)) if name == "myengine"));
    }

    // --- parse: history commands ---

    #[test]
    fn parse_delete_history_command() {
        let input = CommandInput::new("delete-history https://example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::DeleteHistory(url)) if url == "https://example.com"));
    }

    // --- parse: bookmark commands ---

    #[test]
    fn parse_bookmark_add_without_url_means_current_page() {
        let input = CommandInput::new("bookmark-add");
        assert!(matches!(input.parse(), Some(Command::BookmarkAdd(None))));
    }

    #[test]
    fn parse_bookmark_add_with_url() {
        let input = CommandInput::new("bookmark-add https://example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::BookmarkAdd(Some(url))) if url == "https://example.com"));
    }

    #[test]
    fn parse_bookmark_add_auto_prepends_https() {
        let input = CommandInput::new("ba example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::BookmarkAdd(Some(url))) if url == "https://example.com"));
    }

    #[test]
    fn parse_bookmark_del_command() {
        let input = CommandInput::new("bookmark-del https://example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::BookmarkDel(url)) if url == "https://example.com"));
    }

    #[test]
    fn parse_bookmark_del_without_url_returns_none() {
        let input = CommandInput::new("bd");
        assert!(input.parse().is_none());
    }

    #[test]
    fn parse_bookmarks_list_command() {
        let input = CommandInput::new("bookmarks");
        assert!(matches!(input.parse(), Some(Command::Bookmarks)));
        let input = CommandInput::new("bm");
        assert!(matches!(input.parse(), Some(Command::Bookmarks)));
    }

    // --- parse: compat commands ---

    #[test]
    fn parse_compat_add_command() {
        let input = CommandInput::new("compat-add example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::CompatAdd(domain)) if domain == "example.com"));
    }

    #[test]
    fn parse_compat_del_command() {
        let input = CommandInput::new("compat-del example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::CompatDel(domain)) if domain == "example.com"));
    }

    // --- parse: chromium commands ---

    #[test]
    fn parse_chromium_add_command() {
        let input = CommandInput::new("chromium-add example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::ChromiumAdd(domain)) if domain == "example.com"));
    }

    #[test]
    fn parse_chromium_del_command() {
        let input = CommandInput::new("chromium-del example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::ChromiumDel(domain)) if domain == "example.com"));
    }

    #[test]
    fn parse_chromium_list_command() {
        let input = CommandInput::new("chromium-list");
        assert!(matches!(input.parse(), Some(Command::ChromiumList)));
    }

    #[test]
    fn parse_open_chromium_without_url_means_current_page() {
        let input = CommandInput::new("open-chromium");
        assert!(matches!(input.parse(), Some(Command::OpenChromium(None))));
    }

    #[test]
    fn parse_open_chromium_with_url() {
        let input = CommandInput::new("open-chromium example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::OpenChromium(Some(url))) if url == "https://example.com"));
    }

    // --- parse: leading colon (documented vim-style form) ---

    #[test]
    fn parse_strips_leading_colon() {
        let input = CommandInput::new(":settings");
        assert!(matches!(input.parse(), Some(Command::Settings)));
    }

    #[test]
    fn parse_strips_leading_colon_with_args() {
        let input = CommandInput::new(":open https://example.com");
        let cmd = input.parse();
        assert!(matches!(cmd, Some(Command::Open(url)) if url == "https://example.com"));
    }

    // --- parse: edge cases ---

    #[test]
    fn parse_wifi_login_command() {
        assert!(matches!(CommandInput::new("wifi-login").parse(), Some(Command::WifiLogin)));
        assert!(matches!(CommandInput::new(":wifi-login").parse(), Some(Command::WifiLogin)));
        assert!(matches!(CommandInput::new("wifi").parse(), Some(Command::WifiLogin)));
    }

    #[test]
    fn parse_install_app_command() {
        assert!(matches!(CommandInput::new("install-app").parse(), Some(Command::InstallApp)));
        assert!(matches!(CommandInput::new(":install-app").parse(), Some(Command::InstallApp)));
        assert!(matches!(CommandInput::new("ia").parse(), Some(Command::InstallApp)));
    }

    #[test]
    fn parse_login_and_totp_commands() {
        assert!(matches!(CommandInput::new("login").parse(), Some(Command::Login)));
        assert!(matches!(CommandInput::new(":login").parse(), Some(Command::Login)));
        assert!(matches!(CommandInput::new("fill").parse(), Some(Command::Login)));
        assert!(matches!(CommandInput::new("totp").parse(), Some(Command::Totp)));
        assert!(matches!(CommandInput::new("otp").parse(), Some(Command::Totp)));
    }

    #[test]
    fn parse_empty_string_returns_none() {
        let input = CommandInput::new("");
        assert!(input.parse().is_none());
    }

    #[test]
    fn parse_unknown_command_returns_none() {
        let input = CommandInput::new("unknowncmd arg");
        assert!(input.parse().is_none());
    }

    #[test]
    fn parse_open_empty_url_returns_none() {
        let input = CommandInput::new("open ");
        assert!(input.parse().is_none());
    }
}
