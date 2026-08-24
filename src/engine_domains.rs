//! Decides, per-URL, whether Iron should render a page with WebKit
//! (the default engine) or fall back to CEF (for sites WebKit can't
//! handle correctly). Mirrors `compat.rs`'s domain-list pattern
//! deliberately — same persistence shape, same matching rules — but
//! this list controls *which in-process engine renders the page*,
//! not whether the page is punted out to an external browser.
//!
//! This module has no GTK/CEF dependency and is pure logic, so it's
//! unit-testable and buildable standalone regardless of whether the
//! `cef` cargo feature is enabled.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub struct CefDomainList {
    pub domains: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct CefDomainToml {
    domains: Vec<String>,
}

impl Default for CefDomainList {
    fn default() -> Self {
        Self {
            // claude.ai: the original motivating case for this whole
            // hybrid engine — moved here from compat.rs's external-open
            // list so it renders in Iron itself via CEF instead of
            // shelling out to xdg-open.
            domains: vec!["claude.ai".to_string()],
        }
    }
}

impl CefDomainList {
    fn config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".to_string())))
            .join("iron")
            .join("cef_domains.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(contents) = fs::read_to_string(&path) {
            if let Ok(data) = toml::from_str::<CefDomainToml>(&contents) {
                return Self { domains: data.domains };
            }
        }
        Self::default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let data = CefDomainToml { domains: self.domains.clone() };
        let contents = toml::to_string(&data).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(path, contents)
    }

    pub fn add(&mut self, domain: &str) {
        if !self.domains.contains(&domain.to_string()) {
            self.domains.push(domain.to_string());
        }
    }

    pub fn remove(&mut self, domain: &str) -> bool {
        let pos = self.domains.iter().position(|d| d == domain);
        if let Some(idx) = pos {
            self.domains.remove(idx);
            true
        } else {
            false
        }
    }

    pub fn list(&self) -> &[String] {
        &self.domains
    }

    /// An empty list that never matches anything — used for the
    /// about:blank fallback path so a failed engine creation never
    /// recurses into trying the same (possibly broken) engine again.
    pub fn default_empty() -> Self {
        Self { domains: Vec::new() }
    }

    /// True if `url`'s host matches an entry in the list (substring
    /// match on host, same rule compat.rs uses) — meaning this page
    /// should be opened with CEF rather than WebKit.
    pub fn matches(&self, url: &str) -> bool {
        if let Ok(parsed) = url::Url::parse(url) {
            if let Some(host) = parsed.host_str() {
                return self.domains.iter().any(|d| host.contains(d.as_str()));
            }
        }
        self.domains.iter().any(|d| url.contains(d.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_claude_ai_only() {
        assert_eq!(CefDomainList::default().domains, vec!["claude.ai".to_string()]);
    }

    #[test]
    fn add_and_matches() {
        let mut list = CefDomainList::default();
        list.add("example.com");
        assert!(list.matches("https://sub.example.com/page"));
        assert!(!list.matches("https://other.org"));
    }

    #[test]
    fn add_does_not_duplicate() {
        let mut list = CefDomainList::default();
        list.add("example.com");
        list.add("example.com");
        assert_eq!(list.domains.iter().filter(|d| *d == "example.com").count(), 1);
    }

    #[test]
    fn remove_reports_found() {
        let mut list = CefDomainList::default();
        list.add("example.com");
        assert!(list.remove("example.com"));
        assert!(!list.remove("example.com"));
    }

    #[test]
    fn matches_falls_back_to_substring_on_unparseable_input() {
        let mut list = CefDomainList::default();
        list.add("weird-token");
        assert!(list.matches("not a url but has weird-token in it"));
    }
}
