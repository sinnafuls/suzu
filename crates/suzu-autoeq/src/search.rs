//! Finding a model by typing part of its name.

use crate::index::{Index, Model};

/// Lower case letters and digits only, and where the words began.
pub(crate) fn squash(text: &str) -> (String, Vec<usize>) {
    let mut key = String::with_capacity(text.len());
    let mut starts = Vec::new();
    let mut in_word = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if !in_word {
                starts.push(key.len());
            }
            key.extend(c.to_lowercase());
            in_word = true;
        } else if c.is_whitespace() || matches!(c, '-' | '/' | '(' | '+' | '_') {
            in_word = false;
        }
        // Other marks, as in `Wan'er S.G`, do not end a word.
    }
    (key, starts)
}

/// What the user typed. Case, punctuation and the order of words do not matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    words: Vec<String>,
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self {
            words: text
                .split_whitespace()
                .map(|word| squash(word).0)
                .filter(|word| !word.is_empty())
                .collect(),
        }
    }

    /// Positions in `index.models`, best match first.
    pub fn run(&self, index: &Index) -> Vec<usize> {
        let mut found: Vec<(u32, usize)> = index
            .models
            .iter()
            .enumerate()
            .filter_map(|(i, model)| Some((self.score(model)?, i)))
            .collect();
        // Equal scores stay in the order of the names.
        found.sort_unstable();
        found.into_iter().map(|(_, i)| i).collect()
    }

    /// `None` when a word is missing. Lower is better.
    fn score(&self, model: &Model) -> Option<u32> {
        let mut score = 0;
        let mut letters = 0;
        for word in &self.words {
            let Some(first) = model.key.find(word.as_str()) else {
                // `crinacle aria` finds the models they measured, after any
                // whose own name fits.
                let who = |m: &String| m.starts_with(word.as_str());
                if word.chars().count() < 3 || !model.measurers.iter().any(who) {
                    return None;
                }
                score += 1_000;
                continue;
            };
            letters += word.len();
            let at_start = |at: usize| model.starts.binary_search(&at).is_ok();
            let mut hits = model.key.match_indices(word.as_str()).map(|(at, _)| at);
            if !at_start(first) && !hits.any(at_start) {
                score += 1_000;
            }
        }
        if !self.words.is_empty() {
            // Then the names with the least left over.
            score += model.key.len().saturating_sub(letters).min(999) as u32;
        }
        Some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::parse;

    fn index(names: &[&str]) -> Index {
        let lines = names
            .iter()
            .map(|n| format!("- [{n}](./m/in-ear/x) by m\n"));
        parse(&lines.collect::<String>())
    }

    fn find(index: &Index, text: &str) -> Vec<String> {
        let found = Query::new(text).run(index);
        found
            .iter()
            .map(|&i| index.models[i].name.clone())
            .collect()
    }

    #[test]
    fn case_punctuation_and_order_do_not_matter() {
        let index = index(&[
            "TANGZU Wan'er S.G",
            "TANGZU Wan'er 2",
            "Kiwi Ears KE4",
            "Sennheiser HD 650",
            "HD-600",
        ]);
        for text in ["wan er sg", "WANER S.G", "s.g tangzu", "wan'er s g"] {
            assert_eq!(find(&index, text)[0], "TANGZU Wan'er S.G", "{text}");
        }
        assert_eq!(find(&index, "kiwi ke4"), ["Kiwi Ears KE4"]);
        assert_eq!(find(&index, "hd650"), ["Sennheiser HD 650"]);
        assert_eq!(find(&index, "hd 600"), ["HD-600"]);
        assert!(find(&index, "nothing").is_empty());
        assert_eq!(find(&index, "").len(), 5);
        assert_eq!(find(&index, "'.").len(), 5);
    }

    #[test]
    fn measurers_can_be_searched_too() {
        let index = parse(
            "- [Aria](./c/in-ear/x) by crinacle\n- [Aria 2](./r/in-ear/x) by Rtings\n- [KE4](./c/in-ear/x) by crinacle\n",
        );
        assert_eq!(find(&index, "crinacle"), ["KE4", "Aria"]);
        assert_eq!(find(&index, "aria crin"), ["Aria"]);
        assert!(find(&index, "cr").is_empty(), "too short to mean a person");
    }

    #[test]
    fn whole_words_and_short_names_come_first() {
        let index = index(&["Moondrop Aria Snow", "Moondrop Aria", "Malaria X"]);
        assert_eq!(
            find(&index, "aria"),
            ["Moondrop Aria", "Moondrop Aria Snow", "Malaria X"]
        );
    }
}
