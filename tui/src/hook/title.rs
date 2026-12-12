//! The title a session with no custom title takes from its work (#2078, #2112), which the
//! session plugin hands Claude Code at a prompt ([`mod@super::plugins::session`]). In this first part
//! the title is the prompt's first three words. It holds only `[a-z0-9-]`, [`MAX`] bytes at most.
//! No IO.

/// The longest title, in bytes. A longer one is cut at its last dash within it.
const MAX: usize = 48;

/// The title for a session whose prompt is `ask`: its first three words ([`words`]), cut to
/// [`MAX`] ([`cut`]). None when no word is left.
pub fn title(ask: &str) -> Option<String> {
    words(ask).map(|w| cut(&w))
}

/// The first three words of `ask`, each its ASCII letters and digits lowercased, joined by
/// dashes. A word with a `/` or a `\` is a path or a command, and a word with no letter or digit
/// is none.
fn words(ask: &str) -> Option<String> {
    let w: Vec<String> = ask
        .split_whitespace()
        .filter(|w| !w.contains(['/', '\\']))
        .map(|w| {
            w.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .take(3)
        .collect();
    (!w.is_empty()).then(|| w.join("-"))
}

/// `name`, all ASCII, within [`MAX`] bytes: cut at its last dash that keeps it within, else at
/// [`MAX`].
fn cut(name: &str) -> String {
    if name.len() <= MAX {
        return name.to_string();
    }
    name[..name[..=MAX].rfind('-').unwrap_or(MAX)].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2112: the title is the prompt's first three words, each its letters and digits lowercased.
    /// A word that holds a path or a command is skipped, and so is one with no letter or digit.
    #[test]
    fn the_title_is_the_first_three_words_without_paths() {
        assert_eq!(title("Fix the board's resume now").as_deref(), Some("fix-the-boards"));
        assert_eq!(
            title("  Read docs/a.md -- then FIX it's 2nd part").as_deref(),
            Some("read-then-fix")
        );
        assert_eq!(title("it's 2nd").as_deref(), Some("its-2nd"));
        assert_eq!(title("/clear ./notes.md C:\\x"), None);
        assert_eq!(title(""), None);
    }

    /// #2112: a title past [`MAX`] bytes is cut at its last dash within it, or at [`MAX`] when it
    /// has none there. One of exactly [`MAX`] bytes is kept whole.
    #[test]
    fn a_long_title_is_cut_at_its_last_dash_within_max() {
        let az = "abcdefghijklmnopqrstuvwxyz";
        assert_eq!(title(&format!("{az} {az} go")).as_deref(), Some(az));
        let whole = format!("{} {}", "a".repeat(23), "b".repeat(24));
        assert_eq!(title(&whole).map(|t| t.len()), Some(MAX));
        assert_eq!(title(&"a".repeat(60)), Some("a".repeat(MAX)));
    }
}
