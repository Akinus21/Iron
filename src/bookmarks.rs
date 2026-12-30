// src/bookmarks.rs
use std::collections::HashMap;
use std::path::PathBuf;
use rusqlite::{Connection, params};

use crate::history::HistoryItem;

/// A single saved bookmark. Bookmarks are deliberate saves (unlike
/// history, which is automatic), so the `open` command ranks them
/// above plain history hits — see `merge_open_candidates`.
#[derive(Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub tags: Vec<String>,
    /// Milliseconds since the Unix epoch, same convention as history.
    pub added_at: i64,
    /// The bookmark's id on the linked Linkding instance, if it has
    /// been synced there. Needed to delete it remotely.
    pub linkding_id: Option<i64>,
}

/// Manages an SQLite-backed bookmark store at
/// `~/.local/share/iron/bookmarks.sqlite` — the same storage idiom
/// as `HistoryManager` (one rusqlite connection, CREATE TABLE IF NOT
/// EXISTS, errors swallowed to empty results on the read path).
pub struct BookmarkManager {
    db: Connection,
}

impl BookmarkManager {
    pub fn new() -> Self {
        Self::new_impl(None)
    }

    pub fn new_in_memory() -> Self {
        Self::new_impl(Some(Connection::open_in_memory().expect("Cannot open in-memory SQLite")))
    }

    fn new_impl(connection: Option<Connection>) -> Self {
        let path = Self::db_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let db = connection.unwrap_or_else(|| {
            Connection::open(&path).unwrap_or_else(|_| {
                Connection::open_in_memory().expect("Cannot open in-memory SQLite either")
            })
        });
        let _ = db.execute_batch(
            "CREATE TABLE IF NOT EXISTS bookmarks (
                url TEXT PRIMARY KEY,
                title TEXT,
                tags TEXT,
                added_at INTEGER,
                linkding_id INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_bookmarks_added_at ON bookmarks(added_at DESC);
            ");
        BookmarkManager { db }
    }

    fn db_path() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("iron")
            .join("bookmarks.sqlite")
    }

    fn now_millis() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    }

    /// Add (or update) a bookmark for `url`. An existing bookmark
    /// keeps its original `added_at` and Linkding id; a non-empty
    /// `title` replaces the stored one.
    pub fn add(&mut self, url: &str, title: &str, tags: &[String]) {
        let tags_json = serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string());
        let _ = self.db.execute(
            "INSERT INTO bookmarks (url, title, tags, added_at, linkding_id)
             VALUES (?1, ?2, ?3, ?4, NULL)
             ON CONFLICT(url) DO UPDATE SET
                 title = CASE WHEN excluded.title != '' THEN excluded.title ELSE bookmarks.title END,
                 tags = excluded.tags",
            params![url, title, tags_json, Self::now_millis()],
        );
    }

    /// Insert or overwrite a bookmark from the Linkding instance:
    /// the remote copy's title and tags win (Linkding is the shared
    /// source of truth), and its id is recorded. An existing local
    /// bookmark keeps its `added_at`; a new one is stamped with the
    /// provided `added_at`.
    pub fn upsert_from_remote(&mut self, bookmark: &Bookmark) {
        let tags_json = serde_json::to_string(&bookmark.tags).unwrap_or_else(|_| "[]".to_string());
        let _ = self.db.execute(
            "INSERT INTO bookmarks (url, title, tags, added_at, linkding_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(url) DO UPDATE SET
                 title = excluded.title,
                 tags = excluded.tags,
                 linkding_id = excluded.linkding_id",
            params![bookmark.url, bookmark.title, tags_json, bookmark.added_at, bookmark.linkding_id],
        );
    }

    /// Record the Linkding id for a bookmark that was just pushed.
    pub fn set_linkding_id(&mut self, url: &str, id: i64) {
        let _ = self.db.execute(
            "UPDATE bookmarks SET linkding_id = ?1 WHERE url = ?2",
            params![id, url],
        );
    }

    /// Look up a single bookmark by URL.
    pub fn get(&self, url: &str) -> Option<Bookmark> {
        self.query(
            "SELECT url, title, tags, added_at, linkding_id
             FROM bookmarks
             WHERE url = ?1",
            params![url],
        )
        .into_iter()
        .next()
    }

    /// Whether `url` is bookmarked.
    pub fn contains(&self, url: &str) -> bool {
        self.get(url).is_some()
    }

    /// All bookmarks, most recently added first.
    pub fn all(&self) -> Vec<Bookmark> {
        self.query(
            "SELECT url, title, tags, added_at, linkding_id
             FROM bookmarks
             ORDER BY added_at DESC",
            &[],
        )
    }

    /// Remove a bookmark. Returns true if one was present.
    pub fn delete(&mut self, url: &str) -> bool {
        self.db
            .execute("DELETE FROM bookmarks WHERE url = ?1", params![url])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    /// Remove every bookmark.
    pub fn clear(&mut self) {
        let _ = self.db.execute("DELETE FROM bookmarks", rusqlite::params![]);
    }

    fn query(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Vec<Bookmark> {
        let mut stmt = match self.db.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(params, |row| {
            let tags_json: String = row.get(2)?;
            Ok(Bookmark {
                url: row.get(0)?,
                title: row.get(1)?,
                tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                added_at: row.get(3)?,
                linkding_id: row.get(4)?,
            })
        });
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }
}

impl Default for BookmarkManager {
    fn default() -> Self {
        Self::new()
    }
}

/// One row in the `open` command's result list: a page the user can
/// jump to, from history, from bookmarks, or both.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenCandidate {
    pub url: String,
    pub title: String,
    pub is_bookmark: bool,
}

/// Score bonus a bookmark gets over a history hit with the same
/// fuzzy score. Bookmarks were saved deliberately, so on a tie (or
/// near-tie) they should win; the fuzzy substring bonus for a match
/// at the start of the string is +200, so 300 outranks a modest
/// positional advantage without burying a clearly better history
/// match.
pub const BOOKMARK_BOOST: i32 = 300;

/// The candidate list for the palette's bookmarks surface (the
/// `bookmarks` command): every bookmark, in the store's own
/// order (most recently added first), each flagged as a
/// bookmark so the rows render with their ★ marker.
pub fn bookmark_candidates(bookmarks: &[Bookmark]) -> Vec<OpenCandidate> {
    bookmarks
        .iter()
        .map(|b| OpenCandidate {
            url: b.url.clone(),
            title: b.title.clone(),
            is_bookmark: true,
        })
        .collect()
}

/// The host portion of a URL, lowercased, for duplicate
/// grouping: scheme, port, path, query and fragment stripped.
/// A URL with no scheme is treated as starting at its host.
fn candidate_host(url: &str) -> String {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    after_scheme
        .split(['/', '?', '#', ':'])
        .next()
        .unwrap_or("")
        .to_lowercase()
}

/// Collapse near-duplicate candidates: rows that share a
/// normalized title AND a host keep only their first
/// occurrence. Auth-challenge flows are the case that matters
/// (the Dec 29 audit): a sign-in detour leaves a thicket of
/// distinct URLs on one host, all titled e.g. "Sign in –
/// Google Accounts", and they crowd every real page out of the
/// middle column. The input is already ranked, so the first
/// occurrence is the most relevant — and for the recency tail,
/// the most recent. Two exemptions: rows with no title (their
/// URL is their identity, already unique) and bookmarks (a
/// deliberate save is never collapsed away). Bookmarks also
/// never claim a slot: a history row that merely shares a
/// title+host with a bookmark is not the bookmark's duplicate,
/// so it is judged against the other history rows only.
fn dedupe_candidates(candidates: Vec<OpenCandidate>) -> Vec<OpenCandidate> {
    let mut seen: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let mut out = Vec::with_capacity(candidates.len());
    for cand in candidates {
        if cand.is_bookmark {
            out.push(cand);
            continue;
        }
        let title = cand.title.trim().to_lowercase();
        if title.is_empty() {
            out.push(cand);
            continue;
        }
        let key = (title, candidate_host(&cand.url));
        if seen.insert(key) {
            out.push(cand);
        }
    }
    out
}

/// Merge history and bookmark matches for the `open` command into a
/// single ranked candidate list.
///
/// The candidate set is history ∪ bookmarks, deduplicated by URL —
/// a bookmarked page that is also in history appears once, as a
/// bookmark. Scores come from the existing fuzzy matcher
/// (`crate::fuzzy::score`, best of URL and title), with
/// `BOOKMARK_BOOST` added for bookmarks. Ties break toward
/// bookmarks, then toward the most recently visited/added.
pub fn merge_open_candidates(
    query: &str,
    history: Vec<HistoryItem>,
    bookmarks: Vec<Bookmark>,
    limit: usize,
) -> Vec<OpenCandidate> {
    // One entry per URL across both sets: the raw fuzzy score is the
    // best either copy achieves (a bookmark with a stale or empty
    // title can still be found by its history title, and vice
    // versa), and the displayed title is the bookmark's when it has
    // one, else the history copy's.
    struct Entry {
        raw_score: i32,
        is_bookmark: bool,
        timestamp: i64,
        title: String,
    }
    let mut by_url: HashMap<String, Entry> = HashMap::new();

    for item in &history {
        let best = crate::fuzzy::score(query, &item.url)
            .max(crate::fuzzy::score(query, &item.title));
        by_url.insert(
            item.url.clone(),
            Entry {
                raw_score: best,
                is_bookmark: false,
                timestamp: item.last_visit,
                title: item.title.clone(),
            },
        );
    }

    for bm in &bookmarks {
        let best = crate::fuzzy::score(query, &bm.url)
            .max(crate::fuzzy::score(query, &bm.title));
        match by_url.get_mut(&bm.url) {
            Some(entry) => {
                entry.raw_score = entry.raw_score.max(best);
                entry.is_bookmark = true;
                entry.timestamp = entry.timestamp.max(bm.added_at);
                if !bm.title.is_empty() {
                    entry.title = bm.title.clone();
                }
            }
            None => {
                by_url.insert(
                    bm.url.clone(),
                    Entry {
                        raw_score: best,
                        is_bookmark: true,
                        timestamp: bm.added_at,
                        title: bm.title.clone(),
                    },
                );
            }
        }
    }

    // (final score, is_bookmark, timestamp, candidate)
    let mut scored: Vec<(i32, bool, i64, OpenCandidate)> = by_url
        .into_iter()
        .filter(|(_, e)| e.raw_score > 0)
        .map(|(url, e)| {
            let boost = if e.is_bookmark { BOOKMARK_BOOST } else { 0 };
            (
                e.raw_score + boost,
                e.is_bookmark,
                e.timestamp,
                OpenCandidate {
                    url,
                    title: e.title,
                    is_bookmark: e.is_bookmark,
                },
            )
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
    });
    // Rank first, then collapse same-title+host near-duplicates
    // (auth-challenge thickets), then apply the limit — dedupe
    // before the take, so collapsed rows free their slots for
    // real pages below them.
    let ranked: Vec<OpenCandidate> = scored.into_iter().map(|(_, _, _, cand)| cand).collect();
    dedupe_candidates(ranked)
        .into_iter()
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_in_memory() -> BookmarkManager {
        BookmarkManager::new_in_memory()
    }

    fn hist(url: &str, title: &str, last_visit: i64) -> HistoryItem {
        HistoryItem {
            url: url.to_string(),
            title: title.to_string(),
            last_visit,
            visit_count: 1,
        }
    }

    fn bm(url: &str, title: &str, added_at: i64) -> Bookmark {
        Bookmark {
            url: url.to_string(),
            title: title.to_string(),
            tags: Vec::new(),
            added_at,
            linkding_id: None,
        }
    }

    // --- BookmarkManager tests ---

    #[test]
    fn add_and_get_roundtrip() {
        let mut mgr = new_in_memory();
        mgr.add("https://example.com", "Example", &["rust".to_string()]);
        let got = mgr.get("https://example.com").expect("bookmark exists");
        assert_eq!(got.title, "Example");
        assert_eq!(got.tags, vec!["rust".to_string()]);
        assert!(got.linkding_id.is_none());
    }

    #[test]
    fn add_existing_keeps_added_at_and_id_but_updates_title() {
        let mut mgr = new_in_memory();
        mgr.add("https://example.com", "Original", &[]);
        mgr.set_linkding_id("https://example.com", 42);
        let before = mgr.get("https://example.com").unwrap();
        mgr.add("https://example.com", "Updated", &[]);
        let after = mgr.get("https://example.com").unwrap();
        assert_eq!(after.title, "Updated");
        assert_eq!(after.added_at, before.added_at);
        assert_eq!(after.linkding_id, Some(42));
    }

    #[test]
    fn add_with_empty_title_keeps_existing_title() {
        let mut mgr = new_in_memory();
        mgr.add("https://example.com", "Kept", &[]);
        mgr.add("https://example.com", "", &[]);
        assert_eq!(mgr.get("https://example.com").unwrap().title, "Kept");
    }

    #[test]
    fn all_returns_most_recently_added_first() {
        let mut mgr = new_in_memory();
        mgr.add("https://first.com", "First", &[]);
        std::thread::sleep(std::time::Duration::from_millis(10));
        mgr.add("https://second.com", "Second", &[]);
        let all = mgr.all();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].url, "https://second.com");
        assert_eq!(all[1].url, "https://first.com");
    }

    #[test]
    fn delete_removes_and_reports() {
        let mut mgr = new_in_memory();
        mgr.add("https://example.com", "Example", &[]);
        assert!(mgr.delete("https://example.com"));
        assert!(!mgr.delete("https://example.com"));
        assert!(mgr.get("https://example.com").is_none());
    }

    #[test]
    fn upsert_from_remote_overwrites_title_tags_and_id() {
        let mut mgr = new_in_memory();
        mgr.add("https://example.com", "Local Title", &["local".to_string()]);
        let local_added_at = mgr.get("https://example.com").unwrap().added_at;
        mgr.upsert_from_remote(&Bookmark {
            url: "https://example.com".to_string(),
            title: "Remote Title".to_string(),
            tags: vec!["remote".to_string()],
            added_at: 999,
            linkding_id: Some(7),
        });
        let got = mgr.get("https://example.com").unwrap();
        assert_eq!(got.title, "Remote Title");
        assert_eq!(got.tags, vec!["remote".to_string()]);
        assert_eq!(got.linkding_id, Some(7));
        // Local added_at survives a remote upsert.
        assert_eq!(got.added_at, local_added_at);
    }

    // --- merge_open_candidates tests ---

    #[test]
    fn merge_dedupes_by_url_preferring_bookmark() {
        let history = vec![hist("https://example.com", "Example", 100)];
        let bookmarks = vec![bm("https://example.com", "Example", 50)];
        let merged = merge_open_candidates("example", history, bookmarks, 10);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].is_bookmark);
        assert_eq!(merged[0].url, "https://example.com");
    }

    #[test]
    fn merge_bookmark_boost_outranks_equal_history_hit() {
        // Same URL text and title shape, so the raw fuzzy scores are
        // equal; the bookmark must still come first.
        let history = vec![hist("https://alpha-one.com", "Alpha", 9_999)];
        let bookmarks = vec![bm("https://alpha-two.com", "Alpha", 1)];
        let merged = merge_open_candidates("alpha", history, bookmarks, 10);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].is_bookmark, "bookmark should rank first: {:?}", merged);
        assert_eq!(merged[0].url, "https://alpha-two.com");
    }

    #[test]
    fn merge_includes_bookmark_only_and_history_only() {
        let history = vec![hist("https://histonly.com", "Hist", 10)];
        let bookmarks = vec![bm("https://bmonly.com", "Bm", 10)];
        let merged = merge_open_candidates("only", history, bookmarks, 10);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().any(|c| c.url == "https://histonly.com" && !c.is_bookmark));
        assert!(merged.iter().any(|c| c.url == "https://bmonly.com" && c.is_bookmark));
    }

    #[test]
    fn merge_filters_non_matches() {
        let history = vec![hist("https://example.com", "Example", 10)];
        let bookmarks = vec![bm("https://sample.org", "Sample", 10)];
        let merged = merge_open_candidates("zzzz", history, bookmarks, 10);
        assert!(merged.is_empty());
    }

    #[test]
    fn merge_borrows_history_title_for_untitled_bookmark() {
        let history = vec![hist("https://example.com", "Real Page Title", 10)];
        let bookmarks = vec![bm("https://example.com", "", 10)];
        let merged = merge_open_candidates("example", history, bookmarks, 10);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "Real Page Title");
    }

    #[test]
    fn merge_respects_limit() {
        let history: Vec<HistoryItem> = (0..10)
            .map(|i| hist(&format!("https://site{}.com", i), "Site", i))
            .collect();
        let merged = merge_open_candidates("site", history, Vec::new(), 3);
        assert_eq!(merged.len(), 3);
    }

    // --- bookmark_candidates / dedupe_candidates ---

    #[test]
    fn bookmark_candidates_flags_every_row_and_keeps_store_order() {
        let bms = vec![
            bm("https://newer.com", "Newer", 20),
            bm("https://older.com", "Older", 10),
        ];
        let cands = bookmark_candidates(&bms);
        assert_eq!(cands.len(), 2);
        assert!(cands.iter().all(|c| c.is_bookmark));
        assert_eq!(cands[0].url, "https://newer.com");
        assert_eq!(cands[1].url, "https://older.com");
    }

    #[test]
    fn merge_collapses_same_title_same_host_near_duplicates() {
        // The auth-challenge thicket: three distinct sign-in
        // URLs, one title, one host — only the best-ranked
        // (here most recent) survives, and the freed slots let
        // the real page through.
        let history = vec![
            hist("https://accounts.google.com/signin?continue=a", "Sign in – Google Accounts", 300),
            hist("https://accounts.google.com/signin?continue=b", "Sign in – Google Accounts", 200),
            hist("https://accounts.google.com/v3/signin", "Sign in – Google Accounts", 100),
            hist("https://example.com", "Example", 50),
        ];
        let merged = merge_open_candidates("", history, Vec::new(), 10);
        let signins: Vec<_> = merged
            .iter()
            .filter(|c| c.title == "Sign in – Google Accounts")
            .collect();
        assert_eq!(signins.len(), 1, "merged: {:?}", merged);
        assert_eq!(
            signins[0].url,
            "https://accounts.google.com/signin?continue=a"
        );
        assert!(merged.iter().any(|c| c.url == "https://example.com"));
    }

    #[test]
    fn merge_keeps_same_title_on_different_hosts() {
        let history = vec![
            hist("https://a.example.com/home", "Home", 200),
            hist("https://b.example.com/home", "Home", 100),
        ];
        let merged = merge_open_candidates("", history, Vec::new(), 10);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn merge_never_collapses_a_bookmark() {
        // A bookmark sharing title+host with a history row is a
        // deliberate save: both stay.
        let history = vec![hist("https://example.com/a", "Example", 200)];
        let bookmarks = vec![bm("https://example.com/b", "Example", 100)];
        let merged = merge_open_candidates("", history, bookmarks, 10);
        assert_eq!(merged.len(), 2, "merged: {:?}", merged);
        assert!(merged.iter().any(|c| c.is_bookmark));
    }

    #[test]
    fn merge_keeps_untitled_rows_even_on_one_host() {
        // No title → the URL is the identity; distinct URLs are
        // distinct rows.
        let history = vec![
            hist("https://example.com/a", "", 200),
            hist("https://example.com/b", "", 100),
        ];
        let merged = merge_open_candidates("", history, Vec::new(), 10);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn merge_empty_query_lists_bookmarks_then_recent_history() {
        let history = vec![
            hist("https://recent.com", "Recent", 9_999),
            hist("https://older.com", "Older", 1),
        ];
        let bookmarks = vec![bm("https://saved.com", "Saved", 5)];
        let merged = merge_open_candidates("", history, bookmarks, 10);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].url, "https://saved.com");
        assert_eq!(merged[1].url, "https://recent.com");
        assert_eq!(merged[2].url, "https://older.com");
    }
}
