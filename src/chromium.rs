//! "Chromium mode": the fallback for sites WebKit renders badly.
//!
//! The domain list itself lives in `engine_domains::CefDomainList`
//! (`~/.config/iron/cef_domains.toml`, default `claude.ai`). What
//! happens for a listed URL depends on how the binary was built:
//!
//! - Built with `--features cef`: the page renders in-process via the
//!   CEF engine (see `engine.rs` / `cef_browser.rs`) and this module
//!   is not consulted.
//! - Built without CEF — which includes every CI/Homebrew release,
//!   since the `cef` feature is opt-in and CI builds
//!   `--no-default-features`: the URL is handed to an external
//!   Chromium-family browser instead, and Iron does not navigate to
//!   it. Before this module existed, this case silently rendered the
//!   page in WebKit anyway (one `eprintln!` in engine.rs), which is
//!   why "chromium mode" appeared to do nothing at all.
//!
//! The external browser is located by scanning PATH for known
//! Chromium-family executables. `xdg-open` is deliberately only a
//! last resort: if the user has set Iron itself as the default
//! browser (`:default-browser`), `xdg-open` would hand the URL
//! straight back to Iron and the site would load in WebKit after
//! all — an invisible loop.

use crate::engine_domains::CefDomainList;

/// True when this binary contains the in-process CEF engine.
pub fn cef_compiled_in() -> bool {
    cfg!(feature = "cef")
}

/// True when `url` is on the Chromium domain list AND this build has
/// no in-process engine to render it with — i.e. the URL must be
/// handed off externally instead of navigated to in WebKit.
pub fn needs_handoff(url: &str, list: &CefDomainList) -> bool {
    !cef_compiled_in() && list.matches(url)
}

/// Executables tried, in order. The first one found on PATH wins.
/// Chromium proper first (it's the namesake of the mode and the
/// closest to upstream), then Chrome and the other Chromium-family
/// browsers a user plausibly has installed.
const CHROMIUM_CANDIDATES: [&str; 9] = [
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "brave-browser",
    "brave",
    "microsoft-edge-stable",
    "microsoft-edge",
    "ungoogled-chromium",
];

/// Finds a Chromium-family browser executable on PATH, if any.
pub fn find_chromium_binary() -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for candidate in CHROMIUM_CANDIDATES {
            let exe = dir.join(candidate);
            if exe.is_file() {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// Opens `url` in an external Chromium-family browser. Falls back to
/// `xdg-open` when no Chromium-family binary is installed (with the
/// default-browser loop caveat documented at the top of this module).
/// Returns true if a process was spawned successfully.
pub fn open_external_chromium(url: &str) -> bool {
    if let Some(bin) = find_chromium_binary() {
        match std::process::Command::new(&bin).arg(url).spawn() {
            Ok(_) => {
                eprintln!("[chromium] Opened {} in {}", url, bin);
                return true;
            }
            Err(e) => {
                eprintln!("[chromium] Failed to launch {}: {} — falling back to xdg-open", bin, e);
            }
        }
    } else {
        eprintln!("[chromium] No Chromium-family browser found on PATH — falling back to xdg-open");
    }
    match std::process::Command::new("xdg-open").arg(url).spawn() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[chromium] Failed to open {} externally: {}", url, e);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_not_needed_for_unlisted_url() {
        let list = CefDomainList::default();
        assert!(!needs_handoff("https://example.com", &list));
    }

    #[test]
    fn handoff_needed_for_listed_url_without_cef() {
        // This test binary is built without the cef feature in the
        // normal dev/CI flow; if that ever changes, the assertion
        // flips meaning, so gate it on the same cfg the code uses.
        let list = CefDomainList::default();
        if cef_compiled_in() {
            assert!(!needs_handoff("https://claude.ai", &list));
        } else {
            assert!(needs_handoff("https://claude.ai", &list));
        }
    }
}
