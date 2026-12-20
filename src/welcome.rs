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
//! Keyboard model: the page's own JS handles digits 1-9 (open the
//! numbered tile), printable characters (they land in the filter
//! box), and Enter (open the top match, or run a web search when
//! nothing matches). This is safe against Iron's capture-phase key
//! handler because unmodified digits and letters are not Iron
//! bindings — they fall through to the page (the one exception is
//! "/", Iron's find key, which therefore can't be typed into the
//! filter; an acceptable trade).

use crate::history::{HistoryItem, TopSite};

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
             <span class=\"glyph\">{glyph}</span>\
             <span class=\"domain\">{host}</span>\
             <span class=\"visits\">{visits}</span></a>",
            url = html_escape(&site.url),
            search = html_escape(&search_text),
            key = i + 1,
            glyph = html_escape(&glyph(&site.host)),
            host = html_escape(&site.host),
            visits = visits,
        ));
    }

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
        recent_items.push_str(&format!(
            "<a class=\"recent-item\" href=\"{url}\"><span class=\"recent-title\">{label}</span>\
             <span class=\"recent-host\">{host}</span></a>",
            url = html_escape(&item.url),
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
.grid {{
  margin-top: 36px;
  width: min(900px, 94vw);
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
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
.tile.top {{ outline: 2px solid var(--accent); outline-offset: 2px; }}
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
<main class="grid" id="grid">{tiles}</main>
{recent}
<footer>1–9 open a site &nbsp;·&nbsp; type to filter &nbsp;·&nbsp; Shift+: for commands &nbsp;·&nbsp; :wifi-login for hotel Wi-Fi</footer>
<script>
var tiles = Array.prototype.slice.call(document.querySelectorAll('.tile'));
var input = document.getElementById('filter');
var SEARCH_TEMPLATE = {search_template_js};

function applyFilter() {{
  var q = input.value.trim().toLowerCase();
  var first = null;
  tiles.forEach(function (t) {{
    var show = !q || t.getAttribute('data-search').indexOf(q) !== -1;
    t.style.display = show ? '' : 'none';
    t.classList.remove('top');
    if (show && !first) first = t;
  }});
  if (first && q) first.classList.add('top');
  return first;
}}

function openTop() {{
  var q = input.value.trim();
  var first = applyFilter();
  if (first) {{
    window.location.href = first.getAttribute('data-url');
  }} else if (q) {{
    window.location.href = SEARCH_TEMPLATE.replace('{{}}', encodeURIComponent(q));
  }}
}}

input.addEventListener('input', applyFilter);
input.addEventListener('keydown', function (e) {{
  if (e.key === 'Enter') {{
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
  if (/^[1-9]$/.test(e.key) && input.value === '') {{
    var t = tiles[Number(e.key) - 1];
    if (t) {{
      e.preventDefault();
      window.location.href = t.getAttribute('data-url');
    }}
  }} else if (e.key === 'Enter' && input.value !== '') {{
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
        let html = render(&Palette::purple_haze(), &[], &[], "{}");
        assert!(html.contains("duckduckgo.com"));
    }

    #[test]
    fn render_escapes_history_titles() {
        let recent = vec![HistoryItem {
            url: "https://example.com".to_string(),
            title: "<script>alert(1)</script>".to_string(),
            last_visit: 0,
            visit_count: 1,
        }];
        let html = render(&Palette::purple_haze(), &[], &recent, "{}");
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;"));
    }
}
