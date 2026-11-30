//! Finding a web address in terminal text, for Ctrl+click. Programs that mark their links
//! (OSC 8) are handled by the view from the cell itself; this is for addresses printed as
//! plain text, which may wrap over several rows.

use std::ops::Range;

const SCHEMES: &[&str] = &["https://", "http://", "file://"];

/// Characters that end an address: spaces and the quotes and brackets text puts around one.
fn is_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | '│' | '\0')
}

/// The address in `text` (one character per cell) that covers index `at`, as its range and
/// its text. Trailing punctuation belongs to the sentence, not the address; a closing bracket
/// stays only when the address opened one.
pub fn url_at(text: &[char], at: usize) -> Option<(Range<usize>, String)> {
    if at >= text.len() || is_boundary(text[at]) {
        return None;
    }
    let start = (0..at).rev().find(|&i| is_boundary(text[i])).map_or(0, |i| i + 1);
    let end = (at..text.len()).find(|&i| is_boundary(text[i])).unwrap_or(text.len());
    let word: String = text[start..end].iter().collect();
    // The address may start after other text in the same word, as in `(https://…`.
    let (offset, _) = SCHEMES.iter().filter_map(|s| word.find(s).map(|i| (i, s))).min_by_key(|(i, _)| *i)?;
    let begin = start + word[..offset].chars().count();
    let mut stop = end;
    loop {
        let &last = text[begin..stop].last()?;
        let opened = |open: char| text[begin..stop].iter().filter(|&&c| c == open).count();
        let closed = |close: char| text[begin..stop].iter().filter(|&&c| c == close).count();
        let unbalanced = match last {
            ')' => closed(')') > opened('('),
            ']' => closed(']') > opened('['),
            '}' => closed('}') > opened('{'),
            _ => false,
        };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '*') || unbalanced {
            stop -= 1;
        } else {
            break;
        }
    }
    let url: String = text[begin..stop].iter().collect();
    // A scheme with nothing after it is not an address.
    if SCHEMES.contains(&url.as_str()) {
        return None;
    }
    (begin <= at && at < stop).then_some((begin..stop, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(line: &str, at: usize) -> Option<String> {
        let chars: Vec<char> = line.chars().collect();
        url_at(&chars, at).map(|(_, url)| url)
    }

    #[test]
    fn finds_the_address_under_the_pointer() {
        let line = "see https://github.com/owner/repo/pull/34 for details";
        assert_eq!(find(line, 4).as_deref(), Some("https://github.com/owner/repo/pull/34"));
        assert_eq!(find(line, 30).as_deref(), Some("https://github.com/owner/repo/pull/34"));
        assert_eq!(find(line, 0), None);
        assert_eq!(find(line, 46), None);
    }

    #[test]
    fn sentence_punctuation_and_brackets_stay_outside() {
        assert_eq!(find("Open https://example.com/a.", 10).as_deref(), Some("https://example.com/a"));
        assert_eq!(find("(https://example.com/x)", 5).as_deref(), Some("https://example.com/x"));
        assert_eq!(
            find("https://en.wikipedia.org/wiki/Rust_(language)", 3).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(language)")
        );
        assert_eq!(find("\"http://localhost:5173/\"", 3).as_deref(), Some("http://localhost:5173/"));
    }

    #[test]
    fn a_bare_scheme_or_plain_word_is_no_address() {
        assert_eq!(find("https://", 2), None);
        assert_eq!(find("just words here", 5), None);
    }

    #[test]
    fn the_range_covers_only_the_address() {
        let chars: Vec<char> = "x (https://a.io) y".chars().collect();
        let (range, url) = url_at(&chars, 8).unwrap();
        assert_eq!(url, "https://a.io");
        assert_eq!(range, 3..15);
    }
}
