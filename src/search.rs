//! Search engine registry and query builder.

use serde::{Deserialize, Serialize};

/// A named search engine with a URL template where `{}` is replaced by the query.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SearchEngine {
    pub name: String,
    pub template: String,
}

impl SearchEngine {
    /// Build a ready-to-navigate URL for this query.
    pub fn build_url(&self, query: &str) -> String {
        let encoded = urlencoding::encode(query);
        self.template.replace("{}", &encoded)
    }
}

/// Registry of all known engines, with one marked as default.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EngineRegistry {
    pub default: String,
    #[serde(default)]
    pub engines: Vec<SearchEngine>,
}

impl Default for EngineRegistry {
    fn default() -> Self {
        EngineRegistry {
            default: "duckduckgo".to_string(),
            engines: vec![
                SearchEngine {
                    name: "duckduckgo".to_string(),
                    template: "https://duckduckgo.com/?q={}".to_string(),
                },
                SearchEngine {
                    name: "google".to_string(),
                    template: "https://www.google.com/search?q={}".to_string(),
                },
            ],
        }
    }
}

impl EngineRegistry {
    /// Find an engine by name (case-insensitive).
    pub fn find(&self, name: &str) -> Option<&SearchEngine> {
        self.engines
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    /// Return the current default engine.
    pub fn default_engine(&self) -> Option<&SearchEngine> {
        self.find(&self.default)
    }

    /// Add or replace an engine.
    pub fn insert(&mut self, engine: SearchEngine) {
        if let Some(idx) = self
            .engines
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(&engine.name))
        {
            self.engines[idx] = engine;
        } else {
            self.engines.push(engine);
        }
    }

    /// Remove an engine by name. Returns `true` if something was removed.
    pub fn remove(&mut self, name: &str) -> bool {
        if let Some(idx) = self.engines.iter().position(|e| e.name.eq_ignore_ascii_case(name)) {
            self.engines.remove(idx);
            // if we just deleted the default, reset to the first remaining engine
            if self.default.eq_ignore_ascii_case(name) {
                self.default = self.engines.first().map(|e| e.name.clone()).unwrap_or_default();
            }
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- SearchEngine::build_url tests ---

    #[test]
    fn build_url_replaces_placeholder_with_encoded_query() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("hello world");
        assert_eq!(result, "https://example.com/search?q=hello%20world");
    }

    #[test]
    fn build_url_handles_special_characters() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        // Test ampersand
        let result = engine.build_url("foo&bar");
        assert!(result.contains("foo%26bar"));
        // Test spaces
        let result = engine.build_url("foo bar");
        assert!(result.contains("foo%20bar"));
    }

    #[test]
    fn build_url_handles_empty_query() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("");
        assert_eq!(result, "https://example.com/search?q=");
    }

    // --- EngineRegistry::default_engine tests ---

    #[test]
    fn default_engine_returns_default() {
        let registry = EngineRegistry::default();
        let default = registry.default_engine();
        assert!(default.is_some());
        assert_eq!(default.unwrap().name, "duckduckgo");
    }

    // --- EngineRegistry::find tests ---

    #[test]
    fn find_case_insensitive() {
        let registry = EngineRegistry::default();
        assert!(registry.find("GOOGLE").is_some());
        assert!(registry.find("Google").is_some());
        assert!(registry.find("google").is_some());
    }

    #[test]
    fn find_returns_none_for_missing() {
        let registry = EngineRegistry::default();
        assert!(registry.find("nonexistent").is_none());
    }

    // --- EngineRegistry::insert tests ---

    #[test]
    fn insert_adds_new_engine() {
        let mut registry = EngineRegistry::default();
        let new_engine = SearchEngine {
            name: "bing".to_string(),
            template: "https://bing.com/search?q={}".to_string(),
        };
        registry.insert(new_engine);
        assert!(registry.find("bing").is_some());
    }

    #[test]
    fn insert_replaces_existing_engine() {
        let mut registry = EngineRegistry::default();
        let replacement = SearchEngine {
            name: "duckduckgo".to_string(),
            template: "https://ddg.gg/?q={}".to_string(),
        };
        registry.insert(replacement);
        let engine = registry.find("duckduckgo").unwrap();
        assert_eq!(engine.template, "https://ddg.gg/?q={}");
    }

    // --- EngineRegistry::remove tests ---

    #[test]
    fn remove_deletes_engine() {
        let mut registry = EngineRegistry::default();
        assert!(registry.remove("google").is_some());
        assert!(registry.find("google").is_none());
    }

    #[test]
    fn remove_resets_default_if_deleted() {
        let mut registry = EngineRegistry::default();
        registry.remove("duckduckgo");
        // Default should now be something else or empty
        assert!(!registry.default.eq_ignore_ascii_case("duckduckgo"));
    }

    #[test]
    fn remove_returns_false_for_missing() {
        let mut registry = EngineRegistry::default();
        assert!(!registry.remove("nonexistent"));
    }
}
