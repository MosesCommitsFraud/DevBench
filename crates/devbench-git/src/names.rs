//! Branch names for lanes: `<issue>-<short name>`, from an issue's title or a brief's.

/// At most this many characters after the number, so a branch name stays readable.
const MAX: usize = 40;

/// `branch(Some(338), "Login: Fehler bei Umlauten (ä, ö)")` → `338-login-fehler-bei-umlauten-ae-oe`.
/// Without a number (a lane whose ticket comes later) only the short name.
pub fn branch(issue: Option<u64>, title: &str) -> String {
    let slug = slug(title);
    match (issue, slug.is_empty()) {
        (Some(n), true) => n.to_string(),
        (Some(n), false) => format!("{n}-{slug}"),
        (None, true) => "lane".to_string(),
        (None, false) => slug,
    }
}

/// The branch name once the lane has its ticket: the number in front, the rest kept.
pub fn with_issue(branch: &str, issue: u64) -> String {
    let rest = branch.split_once('-').filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit())).map_or(branch, |(_, r)| r);
    format!("{issue}-{rest}")
}

/// Lower case, German umlauts and ß spelled out, other letters without their accents,
/// everything else a single `-`, cut at a word boundary.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(|c| c.to_lowercase()) {
        let piece: &str = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'ß' => "ss",
            'à' | 'á' | 'â' | 'ã' | 'å' => "a",
            'ç' => "c",
            'è' | 'é' | 'ê' | 'ë' => "e",
            'ì' | 'í' | 'î' | 'ï' => "i",
            'ñ' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ø' => "o",
            'ù' | 'ú' | 'û' => "u",
            'ý' | 'ÿ' => "y",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "-",
        };
        out.push_str(piece);
    }
    let mut collapsed = String::new();
    for part in out.split('-').filter(|p| !p.is_empty()) {
        if collapsed.len() + part.len() + 1 > MAX && !collapsed.is_empty() {
            break;
        }
        if !collapsed.is_empty() {
            collapsed.push('-');
        }
        collapsed.push_str(part);
    }
    collapsed.chars().take(MAX).collect::<String>().trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_titles() {
        assert_eq!(branch(Some(338), "Login: Fehler bei Umlauten (ä, ö)"), "338-login-fehler-bei-umlauten-ae-oe");
        assert_eq!(branch(Some(7), "Straße & Größe"), "7-strasse-groesse");
        assert_eq!(branch(Some(12), "Café für naïve Nutzer"), "12-cafe-fuer-naive-nutzer");
        assert_eq!(branch(None, "Add the CLI"), "add-the-cli");
        assert_eq!(branch(Some(5), "!!!"), "5");
        assert_eq!(branch(None, "   "), "lane");
        assert_eq!(branch(Some(1), "日本語 support"), "1-support");
    }

    #[test]
    fn long_titles_are_cut_at_a_word() {
        let b = branch(Some(42), "Make the session list remember its sort order across restarts of the app");
        assert_eq!(b, "42-make-the-session-list-remember-its-sort");
        assert!(b.len() <= 3 + MAX);
        let one_long_word = slug(&"x".repeat(100));
        assert_eq!(one_long_word.len(), MAX);
    }

    #[test]
    fn the_number_goes_in_front_later() {
        assert_eq!(with_issue("add-the-cli", 91), "91-add-the-cli");
        assert_eq!(with_issue("12-add-the-cli", 91), "91-add-the-cli");
        assert_eq!(with_issue("v2-cleanup", 91), "91-v2-cleanup");
    }
}
