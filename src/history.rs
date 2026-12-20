// src/history.rs
use std::path::PathBuf;
use rusqlite::{Connection, params};

/// A single browsing history entry.
#[derive(Debug, Clone)]
pub struct HistoryItem {
    pub url: String,
    pub title: String,
    pub last_visit: i64,
    pub visit_count: i32,
}

/// A site aggregated from history rows for the welcome page's
/// most-visited tiles: every history URL on one host folded into a
/// single entry whose visit count is the host's total.
#[derive(Debug, Clone)]
pub struct TopSite {
    /// Bare host, e.g. "github.com" (a leading "www." is stripped).
    pub host: String,
    /// The most-visited single URL on the host — where the tile goes.
    pub url: String,
    /// Title of that representative URL (may be empty).
    pub title: String,
    /// Summed visit_count across all URLs on the host.
    pub visits: i64,
    /// Most recent last_visit across all URLs on the host.
    pub last_visit: i64,
}

/// Manages an SQLite-backed browsing history at
/// `~/.local/share/iron/history.sqlite`.
pub struct HistoryManager {
    db: Connection,
}

impl HistoryManager {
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
            "CREATE TABLE IF NOT EXISTS history (
                url TEXT PRIMARY KEY,
                title TEXT,
                last_visit INTEGER,
                visit_count INTEGER DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS idx_history_last_visit ON history(last_visit DESC);
            ");
        HistoryManager { db }
    }

    fn db_path() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("iron")
            .join("history.sqlite")
    }

    /// Record (or update) a visit to `url`.
    pub fn add(&mut self, url: &str, title: Option<&str>) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let _ = self.db.execute(
            "INSERT INTO history (url, title, last_visit, visit_count)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(url) DO UPDATE SET
                 last_visit = excluded.last_visit,
                 visit_count = visit_count + 1,
                 title = COALESCE(excluded.title, history.title)",
            params![url, title.unwrap_or(""), now],
        );
    }

    /// Update the title for a URL (e.g. when the page finishes loading).
    pub fn update_title(&mut self, url: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        let _ = self.db.execute(
            "UPDATE history SET title = ?1 WHERE url = ?2",
            params![title, url],
        );
    }

    /// Return the `limit` most recently visited items (unfiltered).
    pub fn recent(&self, limit: usize) -> Vec<HistoryItem> {
        self.query(
            "SELECT url, title, last_visit, visit_count
             FROM history
             ORDER BY last_visit DESC
             LIMIT ?1",
            params![limit as i64],
        )
    }

    /// Return all history items ordered by last_visit desc.
    pub fn all(&self) -> Vec<HistoryItem> {
        self.query(
            "SELECT url, title, last_visit, visit_count
             FROM history
             ORDER BY last_visit DESC",
            &[],
        )
    }

    /// Fuzzy search history by URL and title, returning top `limit` matches
    /// ranked by fuzzy score.
    pub fn fuzzy(&self, query: &str, limit: usize) -> Vec<HistoryItem> {
        if query.is_empty() {
            return self.recent(limit);
        }
        let pattern = format!("%{}%", query);
        let raw = self.query(
            "SELECT url, title, last_visit, visit_count
             FROM history
             WHERE url LIKE ?1 OR title LIKE ?1
             ORDER BY last_visit DESC
             LIMIT ?2",
            params![&pattern, (limit * 3) as i64],
        );

        let mut scored: Vec<(i32, HistoryItem)> = raw
            .into_iter()
            .map(|item| {
                let url_score = crate::fuzzy::score(query, &item.url);
                let title_score = crate::fuzzy::score(query, &item.title);
                let best = url_score.max(title_score);
                (best, item)
            })
            .filter(|(s, _)| *s > 0)
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.into_iter().map(|(_, item)| item).take(limit).collect()
    }

    /// The `limit` most-visited sites, aggregated by host (see
    /// `TopSite`). History rows are per-URL, so without aggregation
    /// one site would fill the welcome page's tile grid with a
    /// dozen near-identical entries. Ranked by total visits, ties
    /// broken by most recent visit.
    pub fn top_sites(&self, limit: usize) -> Vec<TopSite> {
        // Pull a generous window of rows ranked by visits so the
        // aggregation sees every host that could plausibly place.
        let rows = self.query(
            "SELECT url, title, last_visit, visit_count
             FROM history
             WHERE url LIKE 'http://%' OR url LIKE 'https://%'
             ORDER BY visit_count DESC, last_visit DESC
             LIMIT 500",
            &[],
        );
        aggregate_top_sites(rows, limit)
    }

    /// Remove every entry from history.
    pub fn clear(&mut self) {
        let _ = self.db.execute("DELETE FROM history", rusqlite::params![]);
    }

    /// Remove a single URL from history.
    pub fn delete(&mut self, url: &str) {
        let _ = self.db.execute("DELETE FROM history WHERE url = ?1", params![url]);
    }

    fn query(&self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Vec<HistoryItem> {
        let mut stmt = match self.db.prepare(sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(params, |row| {
            Ok(HistoryItem {
                url: row.get(0)?,
                title: row.get(1)?,
                last_visit: row.get(2)?,
                visit_count: row.get(3)?,
            })
        });
        match rows {
            Ok(iter) => iter.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// Fold per-URL history rows into per-host `TopSite`s. Free
/// function (no DB) so the aggregation is unit-testable without a
/// live store. Rows whose URL has no parseable host are skipped.
pub fn aggregate_top_sites(rows: Vec<HistoryItem>, limit: usize) -> Vec<TopSite> {
    use std::collections::HashMap;
    let mut by_host: HashMap<String, TopSite> = HashMap::new();
    // The representative URL is tracked separately: the row with
    // the highest individual visit_count on the host (ties: latest
    // visit) — the page on that site the user actually goes to.
    let mut rep_rank: HashMap<String, (i64, i64)> = HashMap::new();
    for row in rows {
        let parsed = match url::Url::parse(&row.url) {
            Ok(u) => u,
            Err(_) => continue,
        };
        let host = match parsed.host_str() {
            Some(h) => h.strip_prefix("www.").unwrap_or(h).to_string(),
            None => continue,
        };
        let rank = (row.visit_count as i64, row.last_visit);
        let entry = by_host.entry(host.clone()).or_insert_with(|| TopSite {
            host: host.clone(),
            url: row.url.clone(),
            title: row.title.clone(),
            visits: 0,
            last_visit: 0,
        });
        entry.visits += row.visit_count as i64;
        if row.last_visit > entry.last_visit {
            entry.last_visit = row.last_visit;
        }
        let is_better_rep = rep_rank
            .get(&host)
            .map(|&cur| rank > cur)
            .unwrap_or(true);
        if is_better_rep {
            rep_rank.insert(host.clone(), rank);
            entry.url = row.url.clone();
            entry.title = row.title.clone();
        }
    }
    let mut sites: Vec<TopSite> = by_host.into_values().collect();
    sites.sort_by(|a, b| {
        b.visits
            .cmp(&a.visits)
            .then_with(|| b.last_visit.cmp(&a.last_visit))
    });
    sites.truncate(limit);
    sites
}

impl Default for HistoryManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_in_memory() -> HistoryManager {
        HistoryManager::new_in_memory()
    }

    #[test]
    fn new_creates_tables() {
        let manager = new_in_memory();
        // If tables weren't created, queries would return empty
        let items = manager.all();
        assert!(items.is_empty());
    }

    #[test]
    fn add_inserts_new_url() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Example"));
        let items = manager.all();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].url, "https://example.com");
        assert_eq!(items[0].title, "Example");
    }

    #[test]
    fn add_updates_visit_count_on_revisit() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Example"));
        manager.add("https://example.com", Some("Example Updated"));
        let items = manager.all();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].visit_count, 2);
    }

    #[test]
    fn add_updates_title_on_revisit() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Original Title"));
        manager.add("https://example.com", Some("New Title"));
        let items = manager.all();
        assert_eq!(items[0].title, "New Title");
    }

    #[test]
    fn recent_returns_items_sorted_by_last_visit_desc() {
        let mut manager = new_in_memory();
        manager.add("https://first.com", Some("First"));
        std::thread::sleep(std::time::Duration::from_millis(10));
        manager.add("https://second.com", Some("Second"));
        std::thread::sleep(std::time::Duration::from_millis(10));
        manager.add("https://third.com", Some("Third"));
        let recent = manager.recent(10);
        // Most recent first
        assert_eq!(recent[0].url, "https://third.com");
        assert_eq!(recent[1].url, "https://second.com");
        assert_eq!(recent[2].url, "https://first.com");
    }

    #[test]
    fn recent_respects_limit() {
        let mut manager = new_in_memory();
        manager.add("https://first.com", Some("First"));
        manager.add("https://second.com", Some("Second"));
        manager.add("https://third.com", Some("Third"));
        let recent = manager.recent(2);
        assert_eq!(recent.len(), 2);
    }

    #[test]
    fn all_returns_all_items() {
        let mut manager = new_in_memory();
        manager.add("https://one.com", Some("One"));
        manager.add("https://two.com", Some("Two"));
        let all = manager.all();
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn update_title_updates_title() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Original"));
        manager.update_title("https://example.com", "Updated Title");
        let items = manager.all();
        assert_eq!(items[0].title, "Updated Title");
    }

    #[test]
    fn fuzzy_returns_matching_items() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Example Site"));
        manager.add("https://test.com", Some("Test Site"));
        let results = manager.fuzzy("exam", 10);
        assert!(!results.is_empty());
        assert!(results.iter().any(|i| i.url.contains("example")));
    }

    #[test]
    fn fuzzy_empty_query_falls_back_to_recent() {
        let mut manager = new_in_memory();
        manager.add("https://first.com", Some("First"));
        manager.add("https://second.com", Some("Second"));
        let results = manager.fuzzy("", 2);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn fuzzy_returns_items_sorted_by_fuzzy_score() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Example"));
        manager.add("https://example.org", Some("Example Org"));
        let results = manager.fuzzy("exam", 10);
        // Exact substring matches should score higher
        assert_eq!(results[0].url, "https://example.com");
    }

    #[test]
    fn delete_removes_single_url() {
        let mut manager = new_in_memory();
        manager.add("https://example.com", Some("Example"));
        manager.add("https://test.com", Some("Test"));
        manager.delete("https://example.com");
        let items = manager.all();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].url, "https://test.com");
    }

    fn item(url: &str, visits: i32, last: i64) -> HistoryItem {
        HistoryItem {
            url: url.to_string(),
            title: String::new(),
            last_visit: last,
            visit_count: visits,
        }
    }

    #[test]
    fn top_sites_aggregates_by_host_and_strips_www() {
        let rows = vec![
            item("https://www.github.com/a", 3, 100),
            item("https://github.com/b", 5, 200),
            item("https://example.com/", 4, 300),
        ];
        let sites = aggregate_top_sites(rows, 9);
        assert_eq!(sites.len(), 2);
        assert_eq!(sites[0].host, "github.com");
        assert_eq!(sites[0].visits, 8);
        // Representative = the individually most-visited URL.
        assert_eq!(sites[0].url, "https://github.com/b");
        assert_eq!(sites[1].host, "example.com");
    }

    #[test]
    fn top_sites_skips_unparseable_and_respects_limit() {
        let rows = vec![
            item("about:blank", 99, 999),
            item("https://a.com/", 1, 10),
            item("https://b.com/", 2, 20),
        ];
        let sites = aggregate_top_sites(rows, 1);
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].host, "b.com");
    }

    #[test]
    fn clear_removes_all_history() {
        let mut manager = new_in_memory();
        manager.add("https://one.com", Some("One"));
        manager.add("https://two.com", Some("Two"));
        manager.clear();
        let items = manager.all();
        assert!(items.is_empty());
    }
}
