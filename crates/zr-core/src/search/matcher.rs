//! Thin wrapper around `nucleo-matcher`: fuzzy scoring + highlight indices.
//!
//! One [`FuzzyMatcher`] owns the reusable `nucleo` scratch memory (~135KB) and
//! a scratch buffer for non-ASCII haystacks, so callers should keep a single
//! instance for the lifetime of a search pass.

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// Result of a successful fuzzy match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchHit {
    /// nucleo score (higher is better).
    pub score: u32,
    /// Sorted, deduplicated **char** indices into the haystack to highlight.
    pub indices: Vec<usize>,
}

/// Reusable fuzzy matcher. Case-insensitive, smart unicode normalisation.
pub struct FuzzyMatcher {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for FuzzyMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl FuzzyMatcher {
    /// Creates a matcher with `nucleo_matcher::Config::DEFAULT`.
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        }
    }

    /// Matches `needle` against `haystack` and returns the best score plus the
    /// char indices of the matched characters.
    ///
    /// An empty needle never produces a hit here; callers handle the empty
    /// query before matching (empty query => no results).
    pub fn match_indices(&mut self, haystack: &str, needle: &str) -> Option<MatchHit> {
        if needle.is_empty() {
            return None;
        }
        let atom = Atom::new(
            needle,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
            false,
        );
        let mut raw: Vec<u32> = Vec::new();
        let hay = Utf32Str::new(haystack, &mut self.buf);
        let score = atom.indices(hay, &mut self.matcher, &mut raw)?;
        let mut indices: Vec<usize> = raw.into_iter().map(|i| i as usize).collect();
        indices.sort_unstable();
        indices.dedup();
        Some(MatchHit {
            score: u32::from(score),
            indices,
        })
    }

    /// Score-only match (no highlight indices).
    pub fn score(&mut self, haystack: &str, needle: &str) -> Option<u32> {
        if needle.is_empty() {
            return None;
        }
        let atom = Atom::new(
            needle,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
            false,
        );
        let hay = Utf32Str::new(haystack, &mut self.buf);
        atom.score(hay, &mut self.matcher).map(u32::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_needle_never_matches() {
        let mut m = FuzzyMatcher::new();
        assert_eq!(m.match_indices("Notepad", ""), None);
        assert_eq!(m.score("Notepad", ""), None);
    }

    #[test]
    fn matching_is_case_insensitive() {
        let mut m = FuzzyMatcher::new();
        let hit = m
            .match_indices("Notepad", "np")
            .expect("subsequence matches");
        assert!(hit.score > 0);
        let upper = m.match_indices("Notepad", "NP").expect("case folded");
        assert_eq!(hit, upper);
    }

    #[test]
    fn indices_are_sorted_in_range_and_point_at_needle_chars() {
        let mut m = FuzzyMatcher::new();
        let haystack = "Visual Studio Code";
        let needle = "vsc";
        let hit = m.match_indices(haystack, needle).expect("acronym matches");
        assert!(!hit.indices.is_empty());
        let chars: Vec<char> = haystack.chars().collect();
        let mut sorted = hit.indices.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, hit.indices, "indices must be sorted");
        assert!(hit.indices.iter().all(|&i| i < chars.len()));
        let picked: String = hit.indices.iter().map(|&i| chars[i]).collect();
        assert_eq!(picked.to_lowercase(), needle);
    }

    #[test]
    fn non_matching_needle_returns_none() {
        let mut m = FuzzyMatcher::new();
        assert_eq!(m.match_indices("Notepad", "xyz"), None);
        assert_eq!(m.score("Notepad", "xyz"), None);
        // Order matters for fuzzy subsequences.
        assert_eq!(m.match_indices("abc", "cba"), None);
    }

    #[test]
    fn chinese_haystack_supports_direct_match() {
        let mut m = FuzzyMatcher::new();
        let hit = m.match_indices("计算器", "计算").expect("direct CJK match");
        assert_eq!(hit.indices, vec![0, 1]);
    }
}
