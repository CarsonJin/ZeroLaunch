//! Pinyin index for application names (requirement 2).
//!
//! For an application display name we build two lowercase ASCII strings:
//! - `full`: plain pinyin of every CJK character, ASCII alphanumerics kept
//!   as lowercased letters, everything else (spaces, punctuation) skipped;
//! - `initials`: the first letter of every CJK character's pinyin plus every
//!   ASCII alphanumeric character.
//!
//! Each generated character keeps the index of the source character in the
//! original name, so match highlights can be mapped back to the title.

use pinyin::ToPinyin;

/// Precomputed pinyin forms of one application name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinyinIndex {
    /// Plain full pinyin (lowercase, separators removed).
    pub full: String,
    /// Initial letters (lowercase, separators removed).
    pub initials: String,
    full_map: Vec<usize>,
    initials_map: Vec<usize>,
}

impl PinyinIndex {
    /// Builds the pinyin index for `name`. Call once at index-build time.
    pub fn build(name: &str) -> Self {
        let mut full = String::new();
        let mut initials = String::new();
        let mut full_map = Vec::new();
        let mut initials_map = Vec::new();

        for (idx, ch) in name.chars().enumerate() {
            if let Some(py) = ch.to_pinyin() {
                let plain = py.plain();
                for c in plain.chars() {
                    full.push(c);
                    full_map.push(idx);
                }
                if let Some(first) = plain.chars().next() {
                    initials.push(first);
                    initials_map.push(idx);
                }
            } else if ch.is_ascii_alphanumeric() {
                let lower = ch.to_ascii_lowercase();
                full.push(lower);
                full_map.push(idx);
                initials.push(lower);
                initials_map.push(idx);
            } else if let Some(lower) = ch.to_lowercase().next()
                && lower.is_alphanumeric()
            {
                // Non-ASCII, non-CJK letters (e.g. accented Latin): keep lowercased.
                full.push(lower);
                full_map.push(idx);
                initials.push(lower);
                initials_map.push(idx);
            }
            // Whitespace and punctuation are skipped.
        }

        Self {
            full,
            initials,
            full_map,
            initials_map,
        }
    }

    /// Maps character indices in [`Self::full`] back to character indices in
    /// the original name (sorted, deduplicated).
    pub fn name_indices_for_full(&self, key_indices: &[usize]) -> Vec<usize> {
        map_to_name(&self.full_map, key_indices)
    }

    /// Maps character indices in [`Self::initials`] back to character indices
    /// in the original name (sorted, deduplicated).
    pub fn name_indices_for_initials(&self, key_indices: &[usize]) -> Vec<usize> {
        map_to_name(&self.initials_map, key_indices)
    }
}

fn map_to_name(map: &[usize], key_indices: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = key_indices
        .iter()
        .filter_map(|&i| map.get(i).copied())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_name_builds_full_and_initials() {
        let idx = PinyinIndex::build("计算器");
        assert_eq!(idx.full, "jisuanqi");
        assert_eq!(idx.initials, "jsq");
    }

    #[test]
    fn mixed_name_skips_spaces_and_keeps_latin() {
        let idx = PinyinIndex::build("微信 WeChat");
        assert_eq!(idx.full, "weixinwechat");
        assert_eq!(idx.initials, "wxwechat");
    }

    #[test]
    fn english_name_is_lowercased() {
        let idx = PinyinIndex::build("Visual Studio Code");
        assert_eq!(idx.full, "visualstudiocode");
        assert_eq!(idx.initials, "visualstudiocode");
    }

    #[test]
    fn punctuation_is_ignored() {
        // pinyin's plain reading of 乐 is "le" (not "yue").
        let idx = PinyinIndex::build("QQ音乐 - 播放器!");
        assert_eq!(idx.full, "qqyinlebofangqi");
        assert_eq!(idx.initials, "qqylbfq");
    }

    #[test]
    fn key_indices_map_back_to_name_char_indices() {
        let idx = PinyinIndex::build("计算器");
        // "suan" occupies full[2..6] -> source char 算 (index 1).
        assert_eq!(idx.name_indices_for_full(&[2, 3, 4, 5]), vec![1]);
        // initial 'q' (full key index 2) -> source char 器 (index 2).
        assert_eq!(idx.name_indices_for_initials(&[2]), vec![2]);
        // Out-of-range keys are ignored safely.
        assert!(idx.name_indices_for_full(&[99]).is_empty());
    }
}
