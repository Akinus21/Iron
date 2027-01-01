//! Smart resolution for `:open` arguments.
//!
//! `:open` used to load its argument literally, so `:open google`
//! went nowhere useful. `resolve_open` turns the typed text into
//! the URL the user almost certainly meant, with this precedence:
//!
//! 1. **Explicit URL or host-like input** — it has a scheme, or it
//!    is a single whitespace-free token containing a dot, or it is
//!    a localhost / IP literal (port and path allowed). Loaded
//!    as-is when a scheme is present; otherwise `https://` is
//!    prepended, except localhost and IP literals, which get
//!    `http://` (local dev servers do not speak TLS — the same
//!    exception every browser omnibox makes).
//! 2. **History** — fuzzy match (crate::fuzzy) against each
//!    entry's host and page title. Best match wins, ranked by
//!    match quality, then visit count, then recency. This is what
//!    makes `:open nx` land on nx.akinus21.com and `:open parents`
//!    on parents.akinus21.com.
//! 3. **Bare word** — a single word with no history match goes to
//!    `https://<word>.com`.
//! 4. **Search** — anything else (multi-word, no match) goes to
//!    the default search engine's URL template.
//!
//! The function is pure: it takes the typed string, a history
//! snapshot, and the search template, so it is unit-testable
//! without a browser (see the tests below, which also run in a
//! scratch harness outside the full crate).
//!
//! `resolve_open_classified` also reports WHICH rule fired
//! (`OpenKind`). The caller needs it for the navigation-time
//! search fallback: when a URL we synthesized from host-like
//! typed text (rules 1 and 3 — the user typed something that
//! looked like an address but never named a scheme) fails to
//! load because the name does not resolve, the browser replaces
//! the dead navigation with a search for the original text
//! instead of stranding the user on an error page — Chrome's
//! behaviour for the same input. A URL the user typed in full
//! (scheme and all) is NOT eligible: its failure is a real
//! error page's job. The fallback itself lives in
//! webkit_browser.rs; this module only classifies.

/// One history row, as the resolver needs it. A plain snapshot
/// struct so the resolver stays decoupled from the history store.
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: i32,
    pub last_visit: i64,
}

/// Which resolution rule produced the URL. The navigation-time
/// search fallback (see the module docs) is armed only for
/// `HostLike` and `BareWord` — the two rules where Iron
/// synthesized a URL from text the user typed as an address
/// without ever naming a scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenKind {
    /// Empty input; nothing to load.
    Empty,
    /// A complete URL the user typed (scheme present).
    ExplicitUrl,
    /// A scheme-less host-like token; `https://` was prepended.
    HostLike,
    /// A localhost / IP literal; `http://` was prepended.
    LocalLiteral,
    /// A fuzzy match against browsing history.
    History,
    /// A bare word; `https://<word>.com` was synthesized.
    BareWord,
    /// Fell through to the search engine.
    Search,
}

/// Resolve a `:open` argument to the URL to load. Returns an
/// empty string for empty input (the caller loads nothing).
pub fn resolve_open(
    input: &str,
    history: &[HistoryEntry],
    search_template: Option<&str>,
) -> String {
    resolve_open_classified(input, history, search_template).0
}

/// `resolve_open`, also reporting which rule fired.
pub fn resolve_open_classified(
    input: &str,
    history: &[HistoryEntry],
    search_template: Option<&str>,
) -> (String, OpenKind) {
    let input = input.trim();
    if input.is_empty() {
        return (String::new(), OpenKind::Empty);
    }

    // 1. Explicit URL / host-like.
    if let Some((url, kind)) = explicit_url(input) {
        return (url, kind);
    }

    // 2. History fuzzy match on host and title.
    if let Some(url) = history_match(input, history) {
        return (url, OpenKind::History);
    }

    // 3. Bare word -> https://<word>.com
    if is_bare_word(input) {
        return (format!("https://{}.com", input.to_lowercase()), OpenKind::BareWord);
    }

    // 4. Default search engine.
    (search_url_for(input, search_template), OpenKind::Search)
}

/// Rule 4 on its own: the search URL for a query string, using
/// the configured engine's template (DuckDuckGo when no usable
/// template is configured). Also used to build the target of
/// the navigation-time search fallback, where the "query" is
/// the original typed text of a failed host-like navigation.
pub fn search_url_for(input: &str, search_template: Option<&str>) -> String {
    let encoded = urlencoding::encode(input.trim());
    match search_template {
        Some(template) if template.contains("{}") => template.replace("{}", &encoded),
        _ => format!("https://duckduckgo.com/?q={}", encoded),
    }
}

/// Rule 1: return the normalized URL and its kind when the
/// input is an explicit URL or a host-like token, else None.
fn explicit_url(input: &str) -> Option<(String, OpenKind)> {
    // Already has a scheme with an authority part: pass through
    // untouched (https://…, file://…, ftp://…).
    if input.contains("://") {
        return Some((input.to_string(), OpenKind::ExplicitUrl));
    }
    let has_whitespace = input.chars().any(char::is_whitespace);
    if !has_whitespace {
        if let Some(url) = local_literal(input) {
            return Some((url, OpenKind::LocalLiteral));
        }
        // host:port (example.com:8080): the segment before the
        // colon contains a dot, which no scheme in real use does
        // (mailto:, about:, data: all have dot-free schemes).
        let pre_colon = input.split(':').next().unwrap_or("");
        if input.contains(':') && pre_colon.contains('.') {
            return Some((format!("https://{}", input), OpenKind::HostLike));
        }
        // Scheme without "//" (about:blank, data:…, mailto:…):
        // already a complete URL.
        if has_scheme_prefix(input) {
            return Some((input.to_string(), OpenKind::ExplicitUrl));
        }
        // Host-like: one token with a dot (example.com,
        // example.com/path?q=1, sub.example.co.uk).
        if input.contains('.') {
            return Some((format!("https://{}", input), OpenKind::HostLike));
        }
    }
    None
}

/// localhost and IP literals (optionally with :port and /path)
/// resolve over plain http. Returns None for anything else.
fn local_literal(input: &str) -> Option<String> {
    // The host part ends at the first ':' (port) or '/' (path).
    let host = input.split([':', '/']).next().unwrap_or("");
    let is_localhost = host.eq_ignore_ascii_case("localhost") || host.eq_ignore_ascii_case("::1");
    let is_ip =
        host.parse::<std::net::IpAddr>().is_ok() || (host.starts_with('[') && host.ends_with(']'));
    if is_localhost || is_ip {
        Some(format!("http://{}", input))
    } else {
        None
    }
}

/// A `scheme:` prefix per RFC 3986 (letter, then letters, digits,
/// '+', '-', '.'), with no whitespace before the colon.
fn has_scheme_prefix(input: &str) -> bool {
    let mut chars = input.char_indices();
    match chars.next() {
        Some((_, c)) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for (_, c) in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return false;
        }
    }
    false
}

/// Rule 2: best fuzzy history match on host and title, ranked by
/// (match quality, visit count, recency).
fn history_match(query: &str, history: &[HistoryEntry]) -> Option<String> {
    let mut best: Option<(i32, i32, i64, &HistoryEntry)> = None;
    for entry in history {
        let host = url::Url::parse(&entry.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| entry.url.clone());
        let score = crate::fuzzy::score(query, &host).max(crate::fuzzy::score(query, &entry.title));
        if score <= 0 {
            continue;
        }
        let candidate = (score, entry.visit_count, entry.last_visit, entry);
        if best
            .as_ref()
            .is_none_or(|b| (candidate.0, candidate.1, candidate.2) > (b.0, b.1, b.2))
        {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, _, entry)| entry.url.clone())
}

/// Rule 3's shape: one token of hostname-ish characters, no dot,
/// no colon, no slash.
fn is_bare_word(input: &str) -> bool {
    !input.is_empty()
        && input
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: Option<&str> = Some("https://duckduckgo.com/?q={}");

    fn entry(url: &str, title: &str, visits: i32, last: i64) -> HistoryEntry {
        HistoryEntry {
            url: url.to_string(),
            title: title.to_string(),
            visit_count: visits,
            last_visit: last,
        }
    }

    fn gabriel_history() -> Vec<HistoryEntry> {
        vec![
            entry("https://nx.akinus21.com/", "Nx", 53, 300),
            entry("https://parents.akinus21.com/", "Parents Portal", 48, 200),
            entry("https://www.google.com/", "Google", 120, 100),
        ]
    }

    #[test]
    fn dotted_host_gets_https() {
        assert_eq!(resolve_open("google.com", &[], DDG), "https://google.com");
        assert_eq!(
            resolve_open("example.com/some/path?x=1", &[], DDG),
            "https://example.com/some/path?x=1"
        );
    }

    #[test]
    fn bare_google_uses_history_then_dot_com() {
        // With a google.com history row, rule 2 lands on it.
        assert_eq!(
            resolve_open("google", &gabriel_history(), DDG),
            "https://www.google.com/"
        );
        // With no history at all, rule 3 builds google.com.
        assert_eq!(resolve_open("google", &[], DDG), "https://google.com");
    }

    #[test]
    fn short_names_match_history_hosts() {
        let h = gabriel_history();
        assert_eq!(resolve_open("nx", &h, DDG), "https://nx.akinus21.com/");
        assert_eq!(
            resolve_open("parents", &h, DDG),
            "https://parents.akinus21.com/"
        );
    }

    #[test]
    fn full_url_passes_through_unchanged() {
        let url = "https://example.com/x?y=1#frag";
        assert_eq!(resolve_open(url, &gabriel_history(), DDG), url);
        assert_eq!(resolve_open("about:blank", &[], DDG), "about:blank");
    }

    #[test]
    fn host_with_port_is_not_a_scheme() {
        assert_eq!(
            resolve_open("example.com:8080/app", &[], DDG),
            "https://example.com:8080/app"
        );
        assert_eq!(
            resolve_open("mailto:gabriel@example.com", &[], DDG),
            "mailto:gabriel@example.com"
        );
    }

    #[test]
    fn localhost_and_ip_use_http() {
        assert_eq!(
            resolve_open("localhost:8080", &[], DDG),
            "http://localhost:8080"
        );
        assert_eq!(resolve_open("localhost", &[], DDG), "http://localhost");
        assert_eq!(
            resolve_open("127.0.0.1:3000/app", &[], DDG),
            "http://127.0.0.1:3000/app"
        );
    }

    #[test]
    fn multi_word_falls_through_to_search() {
        assert_eq!(
            resolve_open("how do magnets work", &gabriel_history(), DDG),
            "https://duckduckgo.com/?q=how%20do%20magnets%20work"
        );
        // A configured engine template is honoured.
        assert_eq!(
            resolve_open(
                "iron browser",
                &[],
                Some("https://www.google.com/search?q={}")
            ),
            "https://www.google.com/search?q=iron%20browser"
        );
        // No template at all: DuckDuckGo fallback.
        assert_eq!(
            resolve_open("some phrase", &[], None),
            "https://duckduckgo.com/?q=some%20phrase"
        );
    }

    #[test]
    fn title_match_works() {
        let h = vec![entry(
            "https://mail.example.org/inbox",
            "Inbox — Webmail",
            9,
            10,
        )];
        assert_eq!(
            resolve_open("webmail", &h, DDG),
            "https://mail.example.org/inbox"
        );
    }

    #[test]
    fn ranking_prefers_quality_then_visits_then_recency() {
        // Equal match quality (same host and title): more visits wins.
        let h = vec![
            entry("https://panel.example.com/a", "Panel", 3, 900),
            entry("https://panel.example.com/b", "Panel", 40, 100),
        ];
        assert_eq!(
            resolve_open("panel", &h, DDG),
            "https://panel.example.com/b"
        );
        // Equal quality and visits: most recent wins.
        let h = vec![
            entry("https://panel.example.com/a", "Panel", 40, 100),
            entry("https://panel.example.com/b", "Panel", 40, 900),
        ];
        assert_eq!(
            resolve_open("panel", &h, DDG),
            "https://panel.example.com/b"
        );
    }

    #[test]
    fn empty_input_resolves_to_nothing() {
        assert_eq!(resolve_open("", &gabriel_history(), DDG), "");
        assert_eq!(resolve_open("   ", &gabriel_history(), DDG), "");
    }

    #[test]
    fn explicit_beats_history() {
        // google.com typed in full goes to the root, not to a
        // history row on a google subdomain.
        let h = vec![entry("https://maps.google.com/", "Maps", 500, 999)];
        assert_eq!(resolve_open("google.com", &h, DDG), "https://google.com");
    }

    #[test]
    fn classification_names_each_rule() {
        let h = gabriel_history();
        let kind = |s: &str| resolve_open_classified(s, &h, DDG).1;
        assert_eq!(kind(""), OpenKind::Empty);
        assert_eq!(kind("https://example.com/x"), OpenKind::ExplicitUrl);
        assert_eq!(kind("about:blank"), OpenKind::ExplicitUrl);
        assert_eq!(kind("news.ai.com"), OpenKind::HostLike);
        assert_eq!(kind("example.com:8080/app"), OpenKind::HostLike);
        assert_eq!(kind("localhost:8080"), OpenKind::LocalLiteral);
        assert_eq!(kind("127.0.0.1:3000"), OpenKind::LocalLiteral);
        assert_eq!(kind("nx"), OpenKind::History);
        assert_eq!(kind("how do magnets work"), OpenKind::Search);
        // Bare word needs an empty history to reach rule 3.
        assert_eq!(
            resolve_open_classified("flibberty", &[], DDG),
            ("https://flibberty.com".to_string(), OpenKind::BareWord)
        );
    }

    #[test]
    fn search_url_for_uses_the_configured_template() {
        assert_eq!(
            search_url_for("news.ai.com", DDG),
            "https://duckduckgo.com/?q=news.ai.com"
        );
        assert_eq!(
            search_url_for("news.ai.com", Some("https://www.google.com/search?q={}")),
            "https://www.google.com/search?q=news.ai.com"
        );
        assert_eq!(
            search_url_for("two words", None),
            "https://duckduckgo.com/?q=two%20words"
        );
    }
}
