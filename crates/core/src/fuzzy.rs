use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Subsequence fuzzy search, ignoring case and diacritics: "pj898" finds "PROJ-898". `None` if `query` is not a
/// subsequence of `candidate`. Higher is better: consecutive matches, matches at word starts and at the start of the
/// text score more.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    score(&needle(query), candidate)
}

/// Filters and sorts `items` by score; an empty query returns everything in its order.
pub fn fuzzy_filter<T>(items: impl IntoIterator<Item = T>, query: &str, key: impl Fn(&T) -> &str) -> Vec<T> {
    let needle = needle(query);
    if needle.is_empty() {
        return items.into_iter().collect();
    }
    let mut found: Vec<(i32, T)> =
        items.into_iter().filter_map(|item| Some((score(&needle, key(&item))?, item))).collect();
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.into_iter().map(|(_, item)| item).collect()
}

fn needle(query: &str) -> Vec<char> {
    normalize(query).filter(|character| !character.is_whitespace()).collect()
}

fn score(needle: &[char], candidate: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let haystack: Vec<char> = normalize(candidate).collect();
    let mut score = 0;
    let mut index = 0;
    let mut previous = None;
    for character in needle {
        let skipped = haystack[index..].iter().position(|other| other == character)?;
        let found = index + skipped;
        score += 1;
        if found == 0 {
            score += 8;
        } else if "/-_. ".contains(haystack[found - 1]) {
            score += 4;
        }
        if previous.is_some_and(|previous| found == previous + 1) {
            score += 5;
        }
        score -= skipped.min(3) as i32;
        previous = Some(found);
        index = found + 1;
    }
    // On a tie, the shorter text wins.
    Some(score * 100 - haystack.len() as i32)
}

fn normalize(text: &str) -> impl Iterator<Item = char> {
    text.nfd().filter(|character| !is_combining_mark(*character)).flat_map(char::to_lowercase)
}
