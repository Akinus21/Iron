// src/fuzzy.rs
/// Lightweight fuzzy + substring matching for command/history filtering.

/// Score a query against a target.
/// Returns a positive score for matches, 0 for no match.
pub fn score(query: &str, target: &str) -> i32 {
    let q = query.to_lowercase();
    let t = target.to_lowercase();

    if q.is_empty() {
        return 1;
    }
    if t.is_empty() {
        return 0;
    }

    // --- 1. Substring match (highest score) ---
    if let Some(pos) = t.find(&q) {
        let mut score = 1000i32;
        // Bonus for shorter targets (more precise match)
        score -= t.len() as i32 / 10;
        // Bonus for earlier match position
        score -= pos as i32 / 5;
        // Extra bonus for match at start of string or after a separator
        if pos == 0 {
            score += 200;
        } else if t
            .as_bytes()
            .get(pos.saturating_sub(1))
            .map_or(false, |c| is_word_boundary(*c))
        {
            score += 100;
        }
        return score.max(1);
    }

    // --- 2. Character-sequence fallback ---
    let mut t_chars = t.chars().peekable();
    let mut q_chars = q.chars();
    let mut score = 0i32;
    let mut consecutive = 0i32;
    let mut prev_was_boundary = true;

    if let Some(first_q) = q_chars.next() {
        // Find first character
        while let Some(tc) = t_chars.next() {
            if tc == first_q {
                score += if prev_was_boundary { 50 } else { 20 };
                consecutive = 1;
                break;
            }
            prev_was_boundary = is_word_boundary_char(tc);
        }

        // Find remaining characters in order
        for qc in q_chars {
            let mut found = false;
            while let Some(tc) = t_chars.next() {
                if tc == qc {
                    score += if prev_was_boundary { 50 } else { 20 };
                    consecutive += 1;
                    // Bonus for consecutive matches
                    if consecutive > 1 {
                        score += consecutive * 10;
                    }
                    found = true;
                    break;
                }
                prev_was_boundary = is_word_boundary_char(tc);
                consecutive = 0;
            }
            if !found {
                return 0; // Could not match all query characters
            }
        }
    }

    if score > 0 {
        // Penalize for target length (shorter is better)
        score -= t.len() as i32 / 20;
        score.max(1)
    } else {
        0
    }
}

/// Filter a list of strings by fuzzy matching, returning top `limit` matches sorted by score.
pub fn filter<'a>(items: &[&'a str], query: &str, limit: usize) -> Vec<&'a str> {
    if query.is_empty() {
        return items.iter().copied().take(limit).collect();
    }

    let mut scored: Vec<(i32, &'a str)> = items
        .iter()
        .copied()
        .map(|item| (score(query, item), item))
        .filter(|(s, _)| *s > 0)
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    scored.into_iter().map(|(_, item)| item).take(limit).collect()
}

fn is_word_boundary(c: u8) -> bool {
    matches!(c, b'/' | b'.' | b'-' | b'_' | b' ' | b'@' | b':')
}

fn is_word_boundary_char(c: char) -> bool {
    matches!(c, '/' | '.' | '-' | '_' | ' ' | '@' | ':')
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- score() tests ---

    #[test]
    fn score_empty_query_returns_one() {
        assert_eq!(score("", "anything"), 1);
    }

    #[test]
    fn score_empty_target_returns_zero() {
        assert_eq!(score("query", ""), 0);
    }

    #[test]
    fn score_exact_substring_at_start_highest() {
        let s1 = score("foo", "foobar");
        let s2 = score("foo", "barfoo");
        let s3 = score("foo", "barfoobar");
        assert!(s1 > s2, "match at start should score higher than match in middle");
        assert!(s2 > s3, "match in middle should score higher than later match");
    }

    #[test]
    fn score_substring_match_in_middle_scores_high() {
        let s = score("test", "some test string");
        assert!(s > 0, "substring match should return positive score");
    }

    #[test]
    fn score_no_match_returns_zero() {
        assert_eq!(score("xyz", "abc"), 0);
    }

    #[test]
    fn score_character_sequence_match_works() {
        // "o" appears in "world" as character sequence
        let s = score("o", "world");
        assert!(s > 0, "character sequence match should work");
    }

    #[test]
    fn score_case_insensitive() {
        let s1 = score("FOO", "foobar");
        let s2 = score("foo", "FOOBAR");
        assert_eq!(s1, s2, "score should be case insensitive");
    }

    // --- filter() tests ---

    #[test]
    fn filter_empty_query_returns_all_up_to_limit() {
        let items = ["apple", "banana", "cherry", "date"];
        let result = filter(&items, "", 2);
        assert_eq!(result.len(), 2);
        assert_eq!(result, ["apple", "banana"]);
    }

    #[test]
    fn filter_returns_sorted_by_score_desc_then_length_asc() {
        let items = ["foobar", "foo", "foobarlonger"];
        let result = filter(&items, "foo", 10);
        // Should be sorted by score desc, then length asc
        assert_eq!(result[0], "foo"); // highest score, shortest
        assert!(result.contains(&"foobar"));
    }

    #[test]
    fn filter_limit_is_respected() {
        let items = ["test1", "test2", "test3", "test4", "test5"];
        let result = filter(&items, "test", 3);
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn filter_case_insensitive() {
        let items = ["FOO", "foo", "Foo"];
        let result = filter(&items, "foo", 10);
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn filter_no_matches_returns_empty() {
        let items = ["abc", "def", "ghi"];
        let result = filter(&items, "xyz", 10);
        assert!(result.is_empty());
    }

    #[test]
    fn filter_handles_empty_items_slice() {
        let items: [&str; 0] = [];
        let result = filter(&items, "test", 10);
        assert!(result.is_empty());
    }
}
