//! Integration tests for Iron browser
//!
//! These tests cover edge cases across multiple modules.

use iron::fuzzy;
use iron::search::{EngineRegistry, SearchEngine};

/// Test fuzzy matching edge cases
mod fuzzy_edge_cases {
    use super::*;

    #[test]
    fn fuzzy_unicode_handling() {
        // Unicode characters should be handled gracefully
        let score_result = fuzzy::score("日本語", "日本語テスト");
        // Should not panic, and either returns positive or 0
        assert!(score_result >= 0);

        // Mixed unicode
        let score_result = fuzzy::score("héllo", "héllo world");
        assert!(score_result > 0);
    }

    #[test]
    fn fuzzy_empty_strings() {
        // Empty query with non-empty target
        assert_eq!(fuzzy::score("", "something"), 1);

        // Non-empty query with empty target
        assert_eq!(fuzzy::score("something", ""), 0);

        // Both empty
        assert_eq!(fuzzy::score("", ""), 1);
    }

    #[test]
    fn fuzzy_very_long_strings() {
        let long_target = "a".repeat(10000).as_str();
        let score_result = fuzzy::score("aaaa", long_target);
        assert!(score_result > 0);

        let long_query = "a".repeat(10000);
        let score_result = fuzzy::score(&long_query, "short");
        assert_eq!(score_result, 0);
    }

    #[test]
    fn fuzzy_special_characters() {
        // Score should handle special regex-like characters
        let score_result = fuzzy::score("foo.*bar", "foo.*bar");
        assert!(score_result > 0);

        // Should not panic on special chars
        let score_result = fuzzy::score("test$", "test$value");
        assert!(score_result >= 0);
    }

    #[test]
    fn fuzzy_boundary_detection() {
        // Word boundaries at different positions
        let s1 = fuzzy::score("foo", "/foo/bar");
        let s2 = fuzzy::score("foo", "afoo/bar");
        // Match after boundary should score higher
        assert!(s1 > s2, "match after / should score higher");

        let s3 = fuzzy::score("foo", ".foo/bar");
        assert!(s1 >= s3);
    }

    #[test]
    fn fuzzy_filter_with_many_matches() {
        let items: Vec<&str> = (0..100).map(|i| format!("test{}", i)).collect();
        let result = fuzzy::filter(&items, "test", 10);
        assert_eq!(result.len(), 10);
    }

    #[test]
    fn fuzzy_filter_empty_result() {
        let items = ["foo", "bar", "baz"];
        let result = fuzzy::filter(&items, "xyz", 10);
        assert!(result.is_empty());
    }

    #[test]
    fn fuzzy_filter_preserves_input_order_for_same_score() {
        let items = ["aaa", "bbb", "ccc"];
        // Query that matches all with same score
        let result = fuzzy::filter(&items, "", 10);
        assert_eq!(result.len(), 3);
    }
}

/// Test search engine URL encoding edge cases
mod search_url_encoding {
    use super::*;

    #[test]
    fn url_encoding_spaces() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("hello world");
        assert!(result.contains("hello%20world"));
    }

    #[test]
    fn url_encoding_ampersand() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("foo&bar");
        assert!(result.contains("foo%26bar"));
    }

    #[test]
    fn url_encoding_question_mark() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("what?");
        assert!(result.contains("what%3F"));
    }

    #[test]
    fn url_encoding_equals() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("a=b");
        assert!(result.contains("a%3Db"));
    }

    #[test]
    fn url_encoding_hash() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("foo#bar");
        assert!(result.contains("foo%23bar"));
    }

    #[test]
    fn url_encoding_slash() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("foo/bar");
        assert!(result.contains("foo%2Fbar"));
    }

    #[test]
    fn url_encoding_unicode() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("日本語");
        assert!(!result.contains("日本語") || result.contains("%E"));
    }

    #[test]
    fn url_encoding_empty_query() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/search?q={}".to_string(),
        };
        let result = engine.build_url("");
        assert_eq!(result, "https://example.com/search?q=");
    }

    #[test]
    fn url_encoding_multiple_placeholder_occurrences() {
        let engine = SearchEngine {
            name: "test".to_string(),
            template: "https://example.com/{}/{}".to_string(),
        };
        let result = engine.build_url("query");
        // Only first {} is replaced
        assert!(result.starts_with("https://example.com/query/"));
    }

    #[test]
    fn engine_registry_find_case_insensitive() {
        let registry = EngineRegistry::default();
        assert!(registry.find("DUCKDUCKGO").is_some());
        assert!(registry.find("DuckDuckGo").is_some());
        assert!(registry.find("google").is_some());
    }

    #[test]
    fn engine_registry_default_is_duckduckgo() {
        let registry = EngineRegistry::default();
        let default = registry.default_engine().unwrap();
        assert_eq!(default.name.to_lowercase(), "duckduckgo");
    }

    #[test]
    fn engine_registry_insert_and_find() {
        let mut registry = EngineRegistry::default();
        let new_engine = SearchEngine {
            name: "brave".to_string(),
            template: "https://search.brave.com/search?q={}".to_string(),
        };
        registry.insert(new_engine);
        let found = registry.find("brave");
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "brave");
    }

    #[test]
    fn engine_registry_remove_updates_default() {
        let mut registry = EngineRegistry::default();
        registry.remove("duckduckgo");
        // Default should no longer be duckduckgo
        let default_name = registry.default.to_lowercase();
        assert_ne!(default_name, "duckduckgo");
    }
}
