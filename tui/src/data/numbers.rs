//! The PR and issue numbers that a claude names with its pane's description, `cockpit-msg name <Name> "<description>" 3429
//! acme/api#12` (#3439). They belong to the conversation that named them, and each call states all of them. The command
//! asks nobody what a number is.
use super::pull::Pull;
use crate::board::is_session_id;
use crate::panel::changes::{github_repo, owner_repo};

/// The pane option with [`Numbers`]: `<session id> <owner/repo> <number>...`, `-` for a project that is not on github.com.
pub const NUMBERS: &str = "@cockpit_numbers";

/// The most numbers a pane has.
const MOST: usize = 4;

/// The numbers as the claude gave them, each by [`is_number`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Numbers {
    session: String,
    /// The project's `owner/repo` on github.com when they were given
    repo: Option<String>,
    given: Vec<String>,
}

/// Whether `word` is a number in digits, or `owner/repo#` and one. The one check of it, for the command and for what an option
/// or a saved layout holds.
fn is_number(word: &str) -> bool {
    let (repo, n) = word.split_once('#').map_or((None, word), |(r, n)| (Some(r), n));
    let digits = n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit()) && n.starts_with(|c| c != '0');
    digits && !n.is_empty() && repo.is_none_or(|r| owner_repo(r).is_some())
}

/// `words` as the numbers a claude gives, or why they are none.
pub fn given(words: &[String]) -> Result<&[String], &'static str> {
    if !words.iter().all(|w| is_number(w)) {
        Err("Nothing was set: after the description come only PR or issue numbers, as digits or owner/repo#digits")
    } else if words.len() > MOST {
        Err("Nothing was set: up to 4 numbers fit")
    } else {
        Ok(words)
    }
}

impl Numbers {
    /// What the claude of `session` gave, in a project whose remote has the address `origin`. None for no number.
    pub fn new(session: &str, origin: Option<&str>, given: &[String]) -> Option<Numbers> {
        (!given.is_empty()).then(|| Numbers {
            session: session.into(),
            repo: origin.and_then(github_repo),
            given: given.to_vec(),
        })
    }

    /// The value of [`NUMBERS`], none for any other shape.
    pub fn parse(v: &str) -> Option<Numbers> {
        let mut words = v.split(' ').map(String::from);
        let (session, repo) = (words.next()?, words.next()?);
        let given: Vec<String> = words.collect();
        let right = is_session_id(&session) && (repo == "-" || owner_repo(&repo).is_some());
        (right && !given.is_empty() && self::given(&given).is_ok()).then(|| Numbers {
            session,
            repo: Some(repo).filter(|r| r != "-"),
            given,
        })
    }

    pub fn value(&self) -> String {
        format!("{} {} {}", self.session, self.repo.as_deref().unwrap_or("-"), self.words())
    }

    /// Whether the conversation `session` named them.
    pub fn of(&self, session: &str) -> bool {
        self.session == session
    }

    /// As the claude gave them, and gives them again.
    pub fn words(&self) -> String {
        self.given.join(" ")
    }

    /// Each that is on github.com, as the claude gave it, with its repo and its number there. GitHub's numbers have 31 bits.
    pub fn repos(&self) -> impl Iterator<Item = (String, String, u64)> {
        self.given.iter().filter_map(|w| {
            let (repo, n) = w.split_once('#').or_else(|| Some((self.repo.as_deref()?, w)))?;
            let n = n.parse::<i32>().ok()?;
            Some((w.clone(), repo.to_string(), n as u64))
        })
    }

    /// Each as the board shows it, and as the claude gave it, without the pull request that is `shown` beside them: `#12` on
    /// github.com, where an issue and a pull request never have one number.
    pub fn names(&self, shown: Option<&Pull>) -> Vec<(String, &str)> {
        let other = |n: &&String| {
            let (repo, n) = n.split_once('#').map_or((self.repo.as_deref(), n.as_str()), |(r, n)| (Some(r), n));
            !shown.zip(repo).is_some_and(|(pull, repo)| pull.is(repo, n))
        };
        let sign = if self.repo.is_some() { "#" } else { "" };
        let name = |n: &String| if n.contains('#') { n.clone() } else { format!("{sign}{n}") };
        self.given.iter().filter(other).map(|n| (name(n), n.as_str())).collect()
    }
}
