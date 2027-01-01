// src/favicon.rs
//! Iron's per-host favicon store: the icons WebKit fetches for
//! visited pages, kept as PNG files (one per host) under the
//! data dir, so the welcome page can inline real site icons as
//! data URIs at render time instead of falling back to a
//! letter glyph.
//!
//! Capture is in webkit_browser.rs (`setup_favicon_capture`):
//! when a view's favicon lands, its PNG bytes are written here
//! keyed by the page's host. The welcome render reads them
//! back through `icon_data_uris`.

use std::collections::HashMap;
use std::path::PathBuf;

use base64::Engine;

/// The favicons directory: `<data dir>/iron/favicons`, the
/// same root history and bookmarks live under.
pub fn store_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("~/.local/share"))
        .join("iron")
        .join("favicons")
}

/// The on-disk filename for a host's icon. Hosts are DNS names
/// in practice, but a URL host can carry characters that are
/// not filename-safe; anything outside [A-Za-z0-9.-] becomes
/// '_', which keeps the mapping collision-free enough for a
/// display cache (worst case, two exotic hosts share a file).
fn filename_for_host(host: &str) -> String {
    let mut name: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    name.push_str(".png");
    name
}

/// Save `png` as `host`'s icon. Writes only when the bytes
/// differ from what is already stored (favicon-changed fires
/// often; the file churn is not worth it). Best-effort: any IO
/// failure just leaves the previous icon (or the glyph).
pub fn save_icon(host: &str, png: &[u8]) {
    if host.is_empty() || png.is_empty() {
        return;
    }
    let dir = store_dir();
    let path = dir.join(filename_for_host(host));
    if let Ok(existing) = std::fs::read(&path) {
        if existing == png {
            return;
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, png);
}

/// The stored icon for `host` as a `data:image/png;base64,...`
/// URI, ready to drop into an <img src>. None when no icon has
/// been captured for the host yet (the caller falls back to
/// the letter glyph).
pub fn icon_data_uri(host: &str) -> Option<String> {
    let bytes = std::fs::read(store_dir().join(filename_for_host(host))).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    ))
}

/// Data URIs for every host in `hosts` that has a stored icon,
/// keyed by host — the shape the welcome render consumes.
pub fn icon_data_uris<'a, I>(hosts: I) -> HashMap<String, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut out = HashMap::new();
    for host in hosts {
        if !out.contains_key(host) {
            if let Some(uri) = icon_data_uri(host) {
                out.insert(host.to_string(), uri);
            }
        }
    }
    out
}

/// The host a URL's icon is stored under ("" for non-URL or
/// host-less input).
pub fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_filesystem_safe() {
        assert_eq!(filename_for_host("github.com"), "github.com.png");
        assert_eq!(filename_for_host("en.wikipedia.org"), "en.wikipedia.org.png");
        assert_eq!(filename_for_host("[::1]"), "___1_.png");
        assert_eq!(filename_for_host("a/b"), "a_b.png");
    }

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("https://news.ycombinator.com/item?id=1"), "news.ycombinator.com");
        assert_eq!(host_of("http://192.168.1.1:8080/x"), "192.168.1.1");
        assert_eq!(host_of("about:blank"), "");
        assert_eq!(host_of("not a url"), "");
    }
}
