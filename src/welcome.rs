// src/welcome.rs
//! The startup welcome page: most-visited tiles, a type-to-filter
//! jump box, and a recently-visited strip, generated in Rust from
//! Iron's own history store and loaded into the view with
//! `load_html` — it renders fully offline.
//!
//! Shown when a window opens with no URL to restore and the user
//! has not set a custom home page (see build_window in main.rs).
//!
//! Colours come from the active Noctalia theme via
//! `ThemeManager::palette()` (see noctalia.rs), regenerated when
//! the theme changes; the Purple Haze palette below is only the
//! fallback for when no theme values are available.
//!
//! Keyboard model: a roving selection moves across the tiles
//! and the link rows (arrow keys, plus hjkl when not typing in
//! the filter); the selection carries a visible ring and Enter
//! opens it. Digits 1-9 still open the numbered Top Sites tile
//! directly, printable characters land in the filter box (which
//! filters every section), and Enter with text but no match
//! runs a web search. This is safe against Iron's capture-phase
//! key handler because unmodified digits and letters are not
//! Iron bindings — they fall through to the page (the one
//! exception is "/", Iron's find key, which therefore can't be
//! typed into the filter; an acceptable trade).
//!
//! Pin/unpin buttons on the tiles post to the `iron_welcome`
//! script-message handler (see webkit_browser.rs); main.rs
//! updates the config and re-renders the page.

use std::collections::HashMap;

use crate::bookmarks::Bookmark;
use crate::config::PinnedSite;
use crate::download::DownloadItem;
use crate::history::{HistoryItem, TopSite};

/// Everything the welcome page shows beyond Top Sites and
/// Recents, gathered by main.rs's welcome_html: the user's
/// pinned tiles (from the config), the bookmarks strip, the
/// recent-downloads strip, and the captured favicons keyed by
/// host (see favicon.rs).
pub struct WelcomeExtras<'a> {
    pub pinned: &'a [PinnedSite],
    pub bookmarks: &'a [Bookmark],
    pub downloads: &'a [&'a DownloadItem],
    /// host -> `data:image/png;base64,...` for hosts with a
    /// captured icon; a missing host renders the letter glyph.
    pub icons: &'a HashMap<String, String>,
}

impl Default for WelcomeExtras<'_> {
    fn default() -> Self {
        static EMPTY: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
        WelcomeExtras {
            pinned: &[],
            bookmarks: &[],
            downloads: &[],
            icons: EMPTY.get_or_init(HashMap::new),
        }
    }
}

/// The seven colour slots the page's CSS needs, as CSS colour
/// strings ready to drop into the stylesheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub background: String,
    pub card: String,
    pub text: String,
    pub muted: String,
    pub accent: String,
    pub on_accent: String,
    pub secondary: String,
}

impl Palette {
    /// Gabriel's Purple Haze scheme — the fallback when Noctalia
    /// has no theme values to give (no colors.json yet).
    pub fn purple_haze() -> Self {
        Palette {
            background: "#0C070D".to_string(),
            card: "#1D1026".to_string(),
            text: "#F5EFFA".to_string(),
            muted: "#B7A6CC".to_string(),
            accent: "#A8E000".to_string(),
            on_accent: "#0C070D".to_string(),
            secondary: "#6B3FA0".to_string(),
        }
    }
}

/// Escape a string for interpolation into HTML text or a quoted
/// attribute value. History titles and URLs are page-controlled
/// strings; they are data here, never markup.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The tile glyph: the host's first alphanumeric character,
/// uppercased. (Iron has no favicon store of its own, so tiles get
/// a clean letter glyph in the theme accent instead.)
fn glyph(host: &str) -> String {
    host.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

/// The icon-or-glyph face of a tile: the captured favicon
/// image when the store has one for the host, else the letter
/// glyph in the accent circle.
fn tile_face(host: &str, icons: &HashMap<String, String>) -> String {
    match icons.get(host) {
        Some(uri) => format!(
            "<span class=\"glyph\"><img class=\"favicon\" src=\"{}\" alt=\"\"></span>",
            html_escape(uri)
        ),
        None => format!(
            "<span class=\"glyph\">{}</span>",
            html_escape(&glyph(host))
        ),
    }
}

/// A small favicon <img> for a list row, or nothing when no
/// icon was captured for the host.
fn row_icon(host: &str, icons: &HashMap<String, String>) -> String {
    match icons.get(host) {
        Some(uri) => format!(
            "<img class=\"row-favicon\" src=\"{}\" alt=\"\">",
            html_escape(uri)
        ),
        None => String::new(),
    }
}

/// Render the full welcome page document.
///
/// `search_template` is the default search engine's URL template
/// ("{}" placeholder) — the filter box's Enter fallback when no
/// tile matches.
pub fn render(
    palette: &Palette,
    top_sites: &[TopSite],
    recent: &[HistoryItem],
    search_template: &str,
    extras: &WelcomeExtras,
) -> String {
    // A brand-new profile has no history yet; give the page one
    // sensible tile rather than a bare grid.
    let fallback_site;
    let sites: &[TopSite] = if top_sites.is_empty() {
        fallback_site = TopSite {
            host: "duckduckgo.com".to_string(),
            url: "https://duckduckgo.com".to_string(),
            title: "DuckDuckGo".to_string(),
            visits: 0,
            last_visit: 0,
        };
        std::slice::from_ref(&fallback_site)
    } else {
        top_sites
    };

    // Pinned tiles: the user's own section, managed from this
    // page (the button posts an unpin message; see the script).
    let mut pinned_tiles = String::new();
    for site in extras.pinned {
        let host = crate::favicon::host_of(&site.url);
        let label = if site.title.trim().is_empty() {
            host.clone()
        } else {
            site.title.clone()
        };
        let search_text = format!("{} {} {}", host, label, site.url).to_lowercase();
        pinned_tiles.push_str(&format!(
            "<a class=\"tile\" href=\"{url}\" data-url=\"{url}\" data-search=\"{search}\">\
             <button class=\"pin-btn\" data-unpin=\"{url}\" title=\"Unpin\">×</button>\
             {face}\
             <span class=\"domain\">{label}</span>\
             <span class=\"visits\">{host}</span></a>",
            url = html_escape(&site.url),
            search = html_escape(&search_text),
            face = tile_face(&host, extras.icons),
            label = html_escape(&label),
            host = html_escape(&host),
        ));
    }
    let pinned_section = if pinned_tiles.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Pinned</h2><main class=\"grid\">{}</main></section>",
            pinned_tiles
        )
    };

    let mut tiles = String::new();
    for (i, site) in sites.iter().take(9).enumerate() {
        let search_text = format!("{} {}", site.host, site.title).to_lowercase();
        let visits = if site.visits > 0 {
            format!("{} visits", site.visits)
        } else {
            "start page".to_string()
        };
        tiles.push_str(&format!(
            "<a class=\"tile\" href=\"{url}\" data-url=\"{url}\" data-search=\"{search}\">\
             <span class=\"key\">{key}</span>\
             <button class=\"pin-btn\" data-pin=\"{url}\" data-title=\"{title}\" title=\"Pin to this page\">Pin</button>\
             {face}\
             <span class=\"domain\">{host}</span>\
             <span class=\"visits\">{visits}</span></a>",
            url = html_escape(&site.url),
            search = html_escape(&search_text),
            key = i + 1,
            title = html_escape(&site.title),
            face = tile_face(&site.host, extras.icons),
            host = html_escape(&site.host),
            visits = visits,
        ));
    }

    // Bookmarks strip (local + Linkding-synced, one manager).
    let mut bookmark_items = String::new();
    for bm in extras.bookmarks.iter().take(10) {
        let host = crate::favicon::host_of(&bm.url);
        let label = if bm.title.trim().is_empty() {
            bm.url.clone()
        } else {
            bm.title.clone()
        };
        let search_text = format!("{} {} {}", host, label, bm.url).to_lowercase();
        bookmark_items.push_str(&format!(
            "<a class=\"recent-item\" href=\"{url}\" data-search=\"{search}\">{icon}\
             <span class=\"recent-title\">{label}</span>\
             <span class=\"recent-host\">{host}</span></a>",
            url = html_escape(&bm.url),
            search = html_escape(&search_text),
            icon = row_icon(&host, extras.icons),
            label = html_escape(&label),
            host = html_escape(&host),
        ));
    }
    let bookmarks_section = if bookmark_items.is_empty() {
        String::new()
    } else {
        format!(
            "<section class=\"recent\"><h2>Bookmarks</h2>\
             <div class=\"recent-list\">{}</div></section>",
            bookmark_items
        )
    };

    // Recent downloads strip: display rows (a finished file is
    // information, not a navigation target).
    let mut download_items = String::new();
    for item in extras.downloads.iter().take(5) {
        download_items.push_str(&format!(
            "<div class=\"recent-item dl-item\"><span class=\"recent-title\">{name}</span>\
             <span class=\"recent-host\">{path}</span></div>",
            name = html_escape(&item.filename),
            path = html_escape(&item.path),
        ));
    }
    let downloads_section = if download_items.is_empty() {
        String::new()
    } else {
        format!(
            "<section class=\"recent\"><h2>Recent downloads</h2>\
             <div class=\"recent-list\">{}</div></section>",
            download_items
        )
    };

    let mut recent_items = String::new();
    for item in recent
        .iter()
        .filter(|i| i.url.starts_with("http://") || i.url.starts_with("https://"))
        .take(8)
    {
        let host = url::Url::parse(&item.url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_string()))
            .unwrap_or_default();
        let label = if item.title.trim().is_empty() {
            item.url.clone()
        } else {
            item.title.clone()
        };
        let search_text = format!("{} {} {}", host, label, item.url).to_lowercase();
        recent_items.push_str(&format!(
            "<a class=\"recent-item\" href=\"{url}\" data-search=\"{search}\">{icon}\
             <span class=\"recent-title\">{label}</span>\
             <span class=\"recent-host\">{host}</span></a>",
            url = html_escape(&item.url),
            search = html_escape(&search_text),
            icon = row_icon(&host, extras.icons),
            label = html_escape(&label),
            host = html_escape(&host),
        ));
    }
    let recent_section = if recent_items.is_empty() {
        String::new()
    } else {
        format!(
            "<section class=\"recent\"><h2>Recently visited</h2>\
             <div class=\"recent-list\">{}</div></section>",
            recent_items
        )
    };

    // JSON-encoding doubles as a safe JS string literal.
    let search_template_js =
        serde_json::to_string(search_template).unwrap_or_else(|_| "\"\"".to_string());

    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Welcome</title>
<style>
:root {{
  --bg: {bg};
  --card: {card};
  --text: {text};
  --muted: {muted};
  --accent: {accent};
  --on-accent: {on_accent};
  --secondary: {secondary};
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  align-items: center;
  padding: 56px 24px 28px;
  background: var(--bg);
  color: var(--text);
  font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
}}
header {{ text-align: center; }}
#clock {{ font-size: 88px; font-weight: 200; letter-spacing: 3px; line-height: 1; }}
#date {{ margin-top: 10px; font-size: 16px; color: var(--muted); }}
#greeting {{ margin-top: 4px; font-size: 13px; letter-spacing: 2.5px; text-transform: uppercase; color: var(--accent); }}
.filter-wrap {{ margin-top: 40px; width: min(560px, 92vw); }}
#filter {{
  width: 100%;
  padding: 13px 18px;
  font-size: 16px;
  color: var(--text);
  background: var(--card);
  border: 1px solid var(--secondary);
  border-color: color-mix(in srgb, var(--secondary) 55%, transparent);
  border-radius: 12px;
  outline: none;
}}
#filter:focus {{ border-color: var(--accent); }}
#filter::placeholder {{ color: var(--muted); }}
section {{ margin-top: 36px; width: min(900px, 94vw); }}
section h2 {{ font-size: 12px; letter-spacing: 2px; text-transform: uppercase; color: var(--muted); margin: 0 0 10px 4px; }}
.grid {{
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(150px, 220px));
  gap: 16px;
}}
.tile {{
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 7px;
  padding: 20px 12px 16px;
  background: var(--card);
  border: 1px solid var(--secondary);
  border-color: color-mix(in srgb, var(--secondary) 45%, transparent);
  border-radius: 16px;
  color: var(--text);
  text-decoration: none;
  transition: transform 120ms ease, border-color 120ms ease;
}}
.tile:hover {{ transform: translateY(-2px); border-color: var(--accent); }}
.tile.sel, .recent-item.sel {{ outline: 2px solid var(--accent); outline-offset: 2px; }}
.pin-btn {{
  position: absolute;
  top: 6px;
  right: 8px;
  font-size: 11px;
  color: var(--muted);
  background: none;
  border: 1px solid var(--muted);
  border-radius: 4px;
  padding: 0 5px;
  line-height: 1.6;
  cursor: pointer;
}}
.pin-btn:hover {{ color: var(--accent); border-color: var(--accent); }}
.glyph .favicon {{ width: 34px; height: 34px; border-radius: 6px; }}
.row-favicon {{ width: 16px; height: 16px; border-radius: 3px; flex: none; align-self: center; }}
.tile .key {{
  position: absolute;
  top: 8px;
  left: 10px;
  font-size: 11px;
  color: var(--muted);
  border: 1px solid var(--muted);
  border-radius: 4px;
  padding: 0 4px;
  line-height: 1.5;
}}
.tile .glyph {{
  width: 62px;
  height: 62px;
  display: grid;
  place-items: center;
  border-radius: 50%;
  background: color-mix(in srgb, var(--secondary) 30%, transparent);
  color: var(--accent);
  font-size: 38px;
  font-weight: 600;
}}
.tile .domain {{ font-size: 14px; font-weight: 600; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
.tile .visits {{ font-size: 11px; color: var(--muted); }}
.recent {{ margin-top: 44px; width: min(900px, 94vw); }}
.recent h2 {{ font-size: 12px; letter-spacing: 2px; text-transform: uppercase; color: var(--muted); margin: 0 0 8px 4px; }}
.recent-item {{
  display: flex;
  gap: 14px;
  align-items: baseline;
  padding: 7px 10px;
  border-radius: 8px;
  color: var(--text);
  text-decoration: none;
}}
.recent-item:hover {{ background: var(--card); }}
.recent-title {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
.recent-host {{ margin-left: auto; font-size: 12px; color: var(--muted); white-space: nowrap; }}
footer {{ margin-top: auto; padding-top: 36px; font-size: 12px; color: var(--muted); text-align: center; }}
</style>
</head>
<body>
<header>
  <div id="clock">--:--</div>
  <div id="date"></div>
  <div id="greeting"></div>
</header>
<div class="filter-wrap">
  <input id="filter" type="text" placeholder="Type to filter — Enter opens the top match" autocomplete="off" spellcheck="false">
</div>
{pinned}
<section><h2>Top sites</h2><main class="grid" id="grid">{tiles}</main></section>
{bookmarks}
{downloads}
{recent}
<footer>arrows move · Enter opens &nbsp;·&nbsp; 1–9 open a site &nbsp;·&nbsp; type to filter &nbsp;·&nbsp; Shift+: for commands &nbsp;·&nbsp; :wifi-login for hotel Wi-Fi</footer>
<script>
var tiles = Array.prototype.slice.call(document.querySelectorAll('#grid .tile'));
var input = document.getElementById('filter');
var SEARCH_TEMPLATE = {search_template_js};
var sel = null;

function selectables() {{
  return Array.prototype.slice.call(
    document.querySelectorAll('.tile, a.recent-item')
  ).filter(function (el) {{ return el.style.display !== 'none'; }});
}}

function setSel(el) {{
  if (sel) sel.classList.remove('sel');
  sel = el || null;
  if (sel) {{
    sel.classList.add('sel');
    sel.scrollIntoView({{ block: 'nearest' }});
  }}
}}

function applyFilter() {{
  var q = input.value.trim().toLowerCase();
  var items = Array.prototype.slice.call(
    document.querySelectorAll('.tile, a.recent-item'));
  items.forEach(function (t) {{
    var show = !q || (t.getAttribute('data-search') || '').indexOf(q) !== -1;
    t.style.display = show ? '' : 'none';
  }});
  // A section whose selectables are all filtered out hides too
  // (sections with no selectables, like downloads, stay).
  Array.prototype.forEach.call(document.querySelectorAll('section'), function (s) {{
    var kids = s.querySelectorAll('.tile, a.recent-item');
    if (!kids.length) return;
    var any = Array.prototype.some.call(kids, function (k) {{
      return k.style.display !== 'none';
    }});
    s.style.display = any ? '' : 'none';
  }});
  var vis = selectables();
  if (!sel || vis.indexOf(sel) === -1) setSel(vis.length ? vis[0] : null);
}}

function moveSel(dx, dy) {{
  var vis = selectables();
  if (!vis.length) return;
  var i = vis.indexOf(sel);
  if (i === -1) {{ setSel(vis[0]); return; }}
  if (dy === 0) {{
    setSel(vis[Math.min(vis.length - 1, Math.max(0, i + dx))]);
    return;
  }}
  // Vertical: the candidate in the adjacent row band whose
  // centre is horizontally closest (row distance dominates).
  var cur = sel.getBoundingClientRect();
  var cx = cur.left + cur.width / 2;
  var best = null, bestScore = null;
  vis.forEach(function (el) {{
    if (el === sel) return;
    var r = el.getBoundingClientRect();
    var inBand = dy > 0 ? r.top > cur.top + 4 : r.bottom < cur.bottom - 4;
    if (!inBand) return;
    var score = Math.abs(r.top - cur.top) * 10 + Math.abs((r.left + r.width / 2) - cx);
    if (bestScore === null || score < bestScore) {{ bestScore = score; best = el; }}
  }});
  if (best) setSel(best);
}}

function navKey(e) {{
  switch (e.key) {{
    case 'ArrowLeft': moveSel(-1, 0); return true;
    case 'ArrowRight': moveSel(1, 0); return true;
    case 'ArrowUp': moveSel(0, -1); return true;
    case 'ArrowDown': moveSel(0, 1); return true;
  }}
  return false;
}}

function openTop() {{
  var q = input.value.trim();
  if (sel) {{
    window.location.href = sel.getAttribute('href');
  }} else if (q) {{
    window.location.href = SEARCH_TEMPLATE.replace('{{}}', encodeURIComponent(q));
  }}
}}

input.addEventListener('input', applyFilter);
input.addEventListener('keydown', function (e) {{
  if (navKey(e)) {{
    e.preventDefault();
  }} else if (e.key === 'Enter') {{
    e.preventDefault();
    openTop();
  }} else if (e.key === 'Escape') {{
    input.value = '';
    applyFilter();
    input.blur();
  }}
}});

document.addEventListener('keydown', function (e) {{
  if (e.target === input || e.metaKey || e.ctrlKey || e.altKey) return;
  if (navKey(e)) {{
    e.preventDefault();
  }} else if (e.key === 'h') {{
    e.preventDefault();
    moveSel(-1, 0);
  }} else if (e.key === 'l') {{
    e.preventDefault();
    moveSel(1, 0);
  }} else if (e.key === 'k') {{
    e.preventDefault();
    moveSel(0, -1);
  }} else if (e.key === 'j') {{
    e.preventDefault();
    moveSel(0, 1);
  }} else if (e.key === 'p') {{
    // Pin or unpin the selected tile, same as its button.
    e.preventDefault();
    if (sel) {{
      var btn = sel.querySelector('.pin-btn');
      if (btn) btn.click();
    }}
  }} else if (/^[1-9]$/.test(e.key) && input.value === '') {{
    var t = tiles[Number(e.key) - 1];
    if (t) {{
      e.preventDefault();
      window.location.href = t.getAttribute('data-url');
    }}
  }} else if (e.key === 'Enter') {{
    e.preventDefault();
    openTop();
  }} else if (e.key === 'Backspace' && input.value !== '') {{
    e.preventDefault();
    input.value = input.value.slice(0, -1);
    input.focus();
    applyFilter();
  }} else if (e.key.length === 1) {{
    e.preventDefault();
    input.value += e.key;
    input.focus();
    applyFilter();
  }}
}});

// Pin/unpin: the buttons live inside the tile anchors, so the
// click is intercepted here (preventDefault keeps the tile
// from navigating) and posted to Rust, which updates the
// config and re-renders this page.
document.addEventListener('click', function (e) {{
  var pin = e.target.getAttribute && e.target.getAttribute('data-pin');
  var unpin = e.target.getAttribute && e.target.getAttribute('data-unpin');
  if (!pin && !unpin) return;
  e.preventDefault();
  e.stopPropagation();
  var msg = pin
    ? 'pin\t' + pin + '\t' + (e.target.getAttribute('data-title') || '')
    : 'unpin\t' + unpin;
  try {{ window.webkit.messageHandlers.iron_welcome.postMessage(msg); }} catch (err) {{}}
}});

function tick() {{
  var now = new Date();
  document.getElementById('clock').textContent =
    now.toLocaleTimeString('en-GB', {{ hour: '2-digit', minute: '2-digit' }});
  document.getElementById('date').textContent =
    now.toLocaleDateString('en-US', {{ weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' }});
  var h = now.getHours();
  document.getElementById('greeting').textContent =
    h < 5 ? 'Burning the midnight oil' :
    h < 12 ? 'Good morning' :
    h < 18 ? 'Good afternoon' : 'Good evening';
}}
tick();
setInterval(tick, 1000);
applyFilter();
input.focus();
</script>
</body>
</html>"##,
        bg = palette.background,
        card = palette.card,
        text = palette.text,
        muted = palette.muted,
        accent = palette.accent,
        on_accent = palette.on_accent,
        secondary = palette.secondary,
        tiles = tiles,
        pinned = pinned_section,
        bookmarks = bookmarks_section,
        downloads = downloads_section,
        recent = recent_section,
        search_template_js = search_template_js,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(host: &str, url: &str, visits: i64) -> TopSite {
        TopSite {
            host: host.to_string(),
            url: url.to_string(),
            title: String::new(),
            visits,
            last_visit: 0,
        }
    }

    #[test]
    fn escape_neutralises_markup() {
        assert_eq!(
            html_escape("<a href=\"x\">&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"
        );
    }

    #[test]
    fn render_includes_tiles_keys_and_theme() {
        let html = render(
            &Palette::purple_haze(),
            &[site("github.com", "https://github.com", 42)],
            &[],
            "https://duckduckgo.com/?q={}",
            &WelcomeExtras::default(),
        );
        assert!(html.contains("#0C070D"));
        assert!(html.contains("#A8E000"));
        assert!(html.contains("github.com"));
        assert!(html.contains(">1</span>"));
        assert!(html.contains(">G</span>"));
        assert!(html.contains("42 visits"));
        assert!(html.contains("id=\"clock\""));
    }

    #[test]
    fn render_without_history_falls_back_to_a_tile() {
        let html = render(&Palette::purple_haze(), &[], &[], "{}", &WelcomeExtras::default());
        assert!(html.contains("duckduckgo.com"));
    }

    #[test]
    fn render_includes_pinned_bookmarks_and_downloads() {
        let pinned = vec![PinnedSite {
            url: "https://example.org/".to_string(),
            title: "Example".to_string(),
        }];
        let bookmarks = vec![Bookmark {
            url: "https://bm.example.net/page".to_string(),
            title: "Marked".to_string(),
            tags: vec![],
            added_at: 0,
            linkding_id: None,
        }];
        let dl = DownloadItem {
            filename: "report.pdf".to_string(),
            path: "/home/user/Downloads/report.pdf".to_string(),
            done: true,
            failed: false,
            progress: 1.0,
        };
        let downloads = vec![&dl];
        let extras = WelcomeExtras {
            pinned: &pinned,
            bookmarks: &bookmarks,
            downloads: &downloads,
            icons: &HashMap::new(),
        };
        let html = render(
            &Palette::purple_haze(),
            &[site("github.com", "https://github.com", 3)],
            &[],
            "{}",
            &extras,
        );
        assert!(html.contains("<h2>Pinned</h2>"));
        assert!(html.contains("data-unpin=\"https://example.org/\""));
        assert!(html.contains("data-pin=\"https://github.com\""));
        assert!(html.contains("<h2>Bookmarks</h2>"));
        assert!(html.contains("Marked"));
        assert!(html.contains("<h2>Recent downloads</h2>"));
        assert!(html.contains("report.pdf"));
    }

    #[test]
    fn render_uses_favicon_when_captured() {
        let mut icons = HashMap::new();
        icons.insert(
            "github.com".to_string(),
            "data:image/png;base64,iVBORw0KGgo=".to_string(),
        );
        let extras = WelcomeExtras {
            icons: &icons,
            ..Default::default()
        };
        let html = render(
            &Palette::purple_haze(),
            &[site("github.com", "https://github.com", 3)],
            &[],
            "{}",
            &extras,
        );
        assert!(html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""));
        // No letter glyph for a host with an icon.
        assert!(!html.contains(">G</span>"));
    }

    #[test]
    fn render_has_roving_selection_and_pin_bridge() {
        let html = render(
            &Palette::purple_haze(),
            &[site("github.com", "https://github.com", 3)],
            &[],
            "{}",
            &WelcomeExtras::default(),
        );
        assert!(html.contains("ArrowDown"));
        assert!(html.contains("moveSel"));
        assert!(html.contains("iron_welcome"));
        // Recents participate in the filter via data-search.
        let recent = vec![HistoryItem {
            url: "https://example.com/a".to_string(),
            title: "Ex".to_string(),
            last_visit: 0,
            visit_count: 1,
        }];
        let html = render(
            &Palette::purple_haze(),
            &[],
            &recent,
            "{}",
            &WelcomeExtras::default(),
        );
        assert!(html.contains("data-search=\"example.com ex https://example.com/a\""));
    }

    #[test]
    fn render_escapes_history_titles() {
        let recent = vec![HistoryItem {
            url: "https://example.com".to_string(),
            title: "<script>alert(1)</script>".to_string(),
            last_visit: 0,
            visit_count: 1,
        }];
        let html = render(&Palette::purple_haze(), &[], &recent, "{}", &WelcomeExtras::default());
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;"));
    }
}
