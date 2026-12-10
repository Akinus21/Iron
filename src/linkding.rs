// src/linkding.rs
//! Optional sync with a self-hosted Linkding instance.
//!
//! Sync is configured by two settings in `config.toml`:
//! `linkding_url` (the instance base URL, e.g.
//! `https://links.example.com`) and `linkding_token` (an API token
//! from Linkding's settings page). When either is empty, Iron is
//! local-only and this module makes no network calls at all.
//!
//! Reconciliation is a union by URL:
//! - A bookmark present on the instance is pulled down; the
//!   instance's title and tags win (Linkding is the shared source of
//!   truth — it's the copy other browsers and the web UI edit).
//! - A bookmark present only locally is pushed up.
//! - Iron never deletes anything on the instance as part of a sync.
//!   Deleting a bookmark locally *does* attempt an immediate remote
//!   delete (see `spawn_sync_after_delete`); if that attempt fails
//!   (offline, instance down), the next sync will pull the bookmark
//!   back down — a locally deleted bookmark can resurrect. That is
//!   an accepted limitation of union-by-URL sync without tombstones,
//!   and it is why deletes are attempted eagerly while online.
//!
//! Sync runs on a background thread at startup and after local
//! changes. A failure (instance unreachable, bad token) is logged to
//! stderr and otherwise ignored: browsing and the `open` command
//! always work from the local store.

use serde::Deserialize;

use crate::bookmarks::{Bookmark, BookmarkManager};

/// A bookmark as the Linkding REST API represents it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RemoteBookmark {
    pub id: i64,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub tag_names: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ListResponse {
    #[serde(default)]
    results: Vec<RemoteBookmark>,
    #[serde(default)]
    next: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct CreateRequest<'a> {
    url: &'a str,
    title: &'a str,
    tag_names: &'a [String],
}

/// The slice of the Linkding REST API Iron uses. A trait (rather
/// than calling the HTTP client directly from the sync logic) so
/// reconciliation can be unit-tested against a mock.
pub trait LinkdingApi {
    /// Fetch every bookmark on the instance, following pagination.
    fn list_all(&self) -> Result<Vec<RemoteBookmark>, String>;
    /// Create a bookmark on the instance; returns the stored copy.
    fn create(&self, bookmark: &Bookmark) -> Result<RemoteBookmark, String>;
    /// Delete a bookmark from the instance by its id.
    fn delete(&self, id: i64) -> Result<(), String>;
}

/// The real client: plain blocking HTTPS via ureq, token auth.
/// Only ever constructed when both config settings are present.
pub struct LinkdingClient {
    base_url: String,
    token: String,
    agent: ureq::Agent,
}

impl LinkdingClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .build();
        LinkdingClient {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            agent: config.into(),
        }
    }

    fn auth_value(&self) -> String {
        format!("Token {}", self.token)
    }
}

impl LinkdingApi for LinkdingClient {
    fn list_all(&self) -> Result<Vec<RemoteBookmark>, String> {
        let mut all = Vec::new();
        let mut url = Some(format!("{}/api/bookmarks/?limit=100&offset=0", self.base_url));
        // Follow `next` links, with a hard page cap so a misbehaving
        // instance can't loop us forever (100 pages * 100 = 10k
        // bookmarks, far beyond a personal instance).
        for _ in 0..100 {
            let Some(page_url) = url.take() else { break };
            let page: ListResponse = self
                .agent
                .get(&page_url)
                .header("Authorization", &self.auth_value())
                .call()
                .map_err(|e| format!("GET {} failed: {}", page_url, e))?
                .body_mut()
                .read_json()
                .map_err(|e| format!("GET {} returned unreadable JSON: {}", page_url, e))?;
            all.extend(page.results);
            url = page.next;
        }
        Ok(all)
    }

    fn create(&self, bookmark: &Bookmark) -> Result<RemoteBookmark, String> {
        let body = CreateRequest {
            url: &bookmark.url,
            title: &bookmark.title,
            tag_names: &bookmark.tags,
        };
        self.agent
            .post(&format!("{}/api/bookmarks/", self.base_url))
            .header("Authorization", &self.auth_value())
            .send_json(&body)
            .map_err(|e| format!("POST bookmark {} failed: {}", bookmark.url, e))?
            .body_mut()
            .read_json()
            .map_err(|e| format!("POST bookmark {} returned unreadable JSON: {}", bookmark.url, e))
    }

    fn delete(&self, id: i64) -> Result<(), String> {
        self.agent
            .delete(&format!("{}/api/bookmarks/{}/", self.base_url, id))
            .header("Authorization", &self.auth_value())
            .call()
            .map_err(|e| format!("DELETE bookmark {} failed: {}", id, e))?;
        Ok(())
    }
}

/// What a sync would do, computed without touching the network or
/// the store: `upserts` are the remote copies to write locally
/// (remote title/tags win), `pushes` are the local-only bookmarks
/// to create on the instance.
#[derive(Debug, PartialEq)]
pub struct ReconcilePlan {
    pub upserts: Vec<Bookmark>,
    pub pushes: Vec<Bookmark>,
}

/// Pure union-by-URL reconciliation. `now_millis` stamps `added_at`
/// for bookmarks that are new locally (existing local bookmarks
/// keep their own `added_at` when upserted — see
/// `BookmarkManager::upsert_from_remote`).
pub fn reconcile(local: &[Bookmark], remote: &[RemoteBookmark], now_millis: i64) -> ReconcilePlan {
    let local_by_url: std::collections::HashMap<&str, &Bookmark> =
        local.iter().map(|b| (b.url.as_str(), b)).collect();
    let remote_urls: std::collections::HashSet<&str> =
        remote.iter().map(|r| r.url.as_str()).collect();

    let upserts = remote
        .iter()
        .map(|r| Bookmark {
            url: r.url.clone(),
            title: r.title.clone(),
            tags: r.tag_names.clone(),
            added_at: local_by_url
                .get(r.url.as_str())
                .map(|b| b.added_at)
                .unwrap_or(now_millis),
            linkding_id: Some(r.id),
        })
        .collect();

    let pushes = local
        .iter()
        .filter(|b| !remote_urls.contains(b.url.as_str()))
        .cloned()
        .collect();

    ReconcilePlan { upserts, pushes }
}

/// Outcome of one sync pass, for logging.
#[derive(Debug, PartialEq)]
pub struct SyncReport {
    pub pulled: usize,
    pub pushed: usize,
}

/// Run one full sync against the local store. Individual push
/// failures are logged and skipped (the bookmark stays local-only
/// and will be retried next sync); a failure to even list the
/// instance aborts the sync before anything is written.
pub fn sync_bookmarks(
    store: &mut BookmarkManager,
    api: &dyn LinkdingApi,
) -> Result<SyncReport, String> {
    let remote = api.list_all()?;
    let local = store.all();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let plan = reconcile(&local, &remote, now);

    for bookmark in &plan.upserts {
        store.upsert_from_remote(bookmark);
    }

    let mut pushed = 0;
    for bookmark in &plan.pushes {
        match api.create(bookmark) {
            Ok(created) => {
                store.upsert_from_remote(&Bookmark {
                    url: created.url.clone(),
                    title: created.title.clone(),
                    tags: created.tag_names.clone(),
                    added_at: bookmark.added_at,
                    linkding_id: Some(created.id),
                });
                pushed += 1;
            }
            Err(e) => {
                eprintln!("[linkding] {}", e);
            }
        }
    }

    Ok(SyncReport {
        pulled: plan.upserts.len(),
        pushed,
    })
}

/// Kick off a background sync if (and only if) both Linkding
/// settings are present. Safe to call unconditionally at startup
/// and after local changes: with no instance configured it returns
/// without spawning anything.
pub fn spawn_sync(base_url: &str, token: &str) {
    if base_url.trim().is_empty() || token.trim().is_empty() {
        return;
    }
    let base_url = base_url.to_string();
    let token = token.to_string();
    std::thread::spawn(move || {
        let client = LinkdingClient::new(&base_url, &token);
        let mut store = BookmarkManager::new();
        match sync_bookmarks(&mut store, &client) {
            Ok(report) => eprintln!(
                "[linkding] Sync complete: {} pulled, {} pushed",
                report.pulled, report.pushed
            ),
            Err(e) => eprintln!("[linkding] Sync failed: {}", e),
        }
    });
}

/// After a local delete: try to delete the bookmark on the instance
/// too (by its Linkding id, if it had one), then run a normal sync.
/// If the remote delete fails, the bookmark will come back on this
/// very sync — the documented resurrection limitation.
pub fn spawn_sync_after_delete(base_url: &str, token: &str, linkding_id: Option<i64>) {
    if base_url.trim().is_empty() || token.trim().is_empty() {
        return;
    }
    let base_url = base_url.to_string();
    let token = token.to_string();
    std::thread::spawn(move || {
        let client = LinkdingClient::new(&base_url, &token);
        if let Some(id) = linkding_id {
            if let Err(e) = client.delete(id) {
                eprintln!("[linkding] {}", e);
            }
        }
        let mut store = BookmarkManager::new();
        match sync_bookmarks(&mut store, &client) {
            Ok(report) => eprintln!(
                "[linkding] Sync complete: {} pulled, {} pushed",
                report.pulled, report.pushed
            ),
            Err(e) => eprintln!("[linkding] Sync failed: {}", e),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn bm(url: &str, title: &str, added_at: i64) -> Bookmark {
        Bookmark {
            url: url.to_string(),
            title: title.to_string(),
            tags: Vec::new(),
            added_at,
            linkding_id: None,
        }
    }

    fn remote(id: i64, url: &str, title: &str) -> RemoteBookmark {
        RemoteBookmark {
            id,
            url: url.to_string(),
            title: title.to_string(),
            tag_names: Vec::new(),
        }
    }

    // --- reconcile tests ---

    #[test]
    fn reconcile_remote_only_bookmark_is_upserted() {
        let plan = reconcile(&[], &[remote(1, "https://a.com", "A")], 500);
        assert_eq!(plan.upserts.len(), 1);
        assert_eq!(plan.upserts[0].url, "https://a.com");
        assert_eq!(plan.upserts[0].linkding_id, Some(1));
        assert_eq!(plan.upserts[0].added_at, 500);
        assert!(plan.pushes.is_empty());
    }

    #[test]
    fn reconcile_local_only_bookmark_is_pushed() {
        let local = vec![bm("https://local.com", "Local", 100)];
        let plan = reconcile(&local, &[], 500);
        assert_eq!(plan.pushes.len(), 1);
        assert_eq!(plan.pushes[0].url, "https://local.com");
        assert!(plan.upserts.is_empty());
    }

    #[test]
    fn reconcile_shared_url_remote_wins_and_keeps_local_added_at() {
        let local = vec![bm("https://a.com", "Local Title", 100)];
        let mut r = remote(9, "https://a.com", "Remote Title");
        r.tag_names = vec!["shared".to_string()];
        let plan = reconcile(&local, &[r], 500);
        assert_eq!(plan.upserts.len(), 1);
        assert_eq!(plan.upserts[0].title, "Remote Title");
        assert_eq!(plan.upserts[0].tags, vec!["shared".to_string()]);
        assert_eq!(plan.upserts[0].added_at, 100);
        assert!(plan.pushes.is_empty(), "shared URL must not be pushed back");
    }

    #[test]
    fn reconcile_union_of_disjoint_sets() {
        let local = vec![bm("https://local.com", "Local", 100)];
        let remote = vec![remote(1, "https://remote.com", "Remote")];
        let plan = reconcile(&local, &remote, 500);
        assert_eq!(plan.upserts.len(), 1);
        assert_eq!(plan.pushes.len(), 1);
    }

    #[test]
    fn reconcile_empty_inputs_empty_plan() {
        let plan = reconcile(&[], &[], 500);
        assert!(plan.upserts.is_empty());
        assert!(plan.pushes.is_empty());
    }

    // --- sync_bookmarks tests with a mock API ---

    struct MockApi {
        remote: Vec<RemoteBookmark>,
        created: RefCell<Vec<Bookmark>>,
        fail_create_for: Option<String>,
        next_id: RefCell<i64>,
    }

    impl MockApi {
        fn new(remote: Vec<RemoteBookmark>) -> Self {
            MockApi {
                remote,
                created: RefCell::new(Vec::new()),
                fail_create_for: None,
                next_id: RefCell::new(1000),
            }
        }
    }

    impl LinkdingApi for MockApi {
        fn list_all(&self) -> Result<Vec<RemoteBookmark>, String> {
            Ok(self.remote.clone())
        }

        fn create(&self, bookmark: &Bookmark) -> Result<RemoteBookmark, String> {
            if self.fail_create_for.as_deref() == Some(bookmark.url.as_str()) {
                return Err("mock create failure".to_string());
            }
            self.created.borrow_mut().push(bookmark.clone());
            let mut id = self.next_id.borrow_mut();
            *id += 1;
            Ok(RemoteBookmark {
                id: *id,
                url: bookmark.url.clone(),
                title: bookmark.title.clone(),
                tag_names: bookmark.tags.clone(),
            })
        }

        fn delete(&self, _id: i64) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn sync_pulls_remote_and_pushes_local() {
        let mut store = BookmarkManager::new_in_memory();
        store.add("https://local.com", "Local", &[]);
        let api = MockApi::new(vec![remote(1, "https://remote.com", "Remote")]);

        let report = sync_bookmarks(&mut store, &api).expect("sync ok");
        assert_eq!(report.pulled, 1);
        assert_eq!(report.pushed, 1);

        let all = store.all();
        assert_eq!(all.len(), 2);
        let pulled = store.get("https://remote.com").unwrap();
        assert_eq!(pulled.linkding_id, Some(1));
        let pushed = store.get("https://local.com").unwrap();
        assert!(pushed.linkding_id.is_some(), "pushed bookmark records its new id");
    }

    #[test]
    fn sync_remote_title_wins_for_shared_url() {
        let mut store = BookmarkManager::new_in_memory();
        store.add("https://a.com", "Stale Local Title", &[]);
        let api = MockApi::new(vec![remote(3, "https://a.com", "Fresh Remote Title")]);

        sync_bookmarks(&mut store, &api).expect("sync ok");
        assert_eq!(store.get("https://a.com").unwrap().title, "Fresh Remote Title");
        assert!(api.created.borrow().is_empty(), "shared URL is not re-pushed");
    }

    #[test]
    fn sync_push_failure_keeps_bookmark_local() {
        let mut store = BookmarkManager::new_in_memory();
        store.add("https://bad.com", "Bad", &[]);
        store.add("https://good.com", "Good", &[]);
        let mut api = MockApi::new(vec![]);
        api.fail_create_for = Some("https://bad.com".to_string());

        let report = sync_bookmarks(&mut store, &api).expect("sync completes despite one bad push");
        assert_eq!(report.pushed, 1);
        assert!(store.get("https://bad.com").unwrap().linkding_id.is_none());
        assert!(store.get("https://good.com").unwrap().linkding_id.is_some());
    }

    #[test]
    fn sync_list_failure_writes_nothing() {
        struct FailingApi;
        impl LinkdingApi for FailingApi {
            fn list_all(&self) -> Result<Vec<RemoteBookmark>, String> {
                Err("instance unreachable".to_string())
            }
            fn create(&self, _b: &Bookmark) -> Result<RemoteBookmark, String> {
                unreachable!()
            }
            fn delete(&self, _id: i64) -> Result<(), String> {
                unreachable!()
            }
        }
        let mut store = BookmarkManager::new_in_memory();
        store.add("https://local.com", "Local", &[]);
        let result = sync_bookmarks(&mut store, &FailingApi);
        assert!(result.is_err());
        let all = store.all();
        assert_eq!(all.len(), 1);
        assert!(all[0].linkding_id.is_none());
    }
}
