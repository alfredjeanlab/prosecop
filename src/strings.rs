//! The check of the string literals of code against the rules of a ruleset's `strings.txt`.
//!
//! A string literal differs from a doc in ways that decide the literals checked and the rules:
//!
//! - Most literals are code, a key or a list of words rather than prose, so only a literal that reads as a sentence
//!   or a clause of one is checked.
//! - A message is often built from fragments, so a literal may start in lower case, mid-sentence or after a comma.
//! - A placeholder or a span of code stands for a word or a clause, and is matched as one word.
//! - A message is terse by design, so a colon before a detail and a missing full stop are both sound.
//!
//! The literals of tests are skipped, because an assertion's message is read by whoever broke it rather than shown.

use std::collections::BTreeSet;

use crate::lex::{self, Lang, Token};
use crate::patterns::{self, Found, Paragraph, Rules};
use crate::python::docstrings;
use crate::rules::{Kind, Ruleset};
use crate::{Lines, Output, py_space};

/// Lowercase words, one of which a sentence or a clause of English nearly always has and a list of names does not.
const FUNCTION_WORDS: &[&str] = &[
    "a", "an", "the", "is", "are", "was", "were", "be", "been", "not", "no", "to", "of", "in", "on", "at", "by", "for",
    "from", "with", "without", "and", "or", "but", "if", "may", "might", "must", "can", "could", "would", "will",
    "should", "has", "have", "had", "does", "do", "did", "it", "its", "this", "that", "which", "whose", "than", "as",
    "into", "only", "each", "every",
];

/// Whether the string literals of a file of `lang` are checked.
pub fn reads(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Python | Lang::Script)
}

/// Whether the file at `path` has only tests, by its name or its folder.
fn test_file(path: &str) -> bool {
    regex!(r"(?:^|/)(?:tests?|__tests__)/|(?:^|/)(?:tests\.rs|test_[^/]*\.py|[^/]*_test\.py|conftest\.py)$")
        .is_match(path)
        || regex!(r"\.(?:test|spec)\.[cm]?[jt]sx?$").is_match(path)
}

/// Turns the string literal `literal` of `lang` into the text that it reads as, without its prefix and quotes.
///
/// - An escape of a line break, a tab or a quote becomes the character that it stands for, and an escaped line break
///   joins two lines.
/// - A placeholder such as `{name}`, `${name}` or `%s` is the word `X`, as a span of code is.
/// - A doubled brace of a format string is a parenthesis, so that it is not taken for a placeholder.
fn body(literal: &str, lang: Lang) -> String {
    let body = literal.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '#');
    let body = body.trim_start_matches(['"', '\'', '`']).trim_end_matches(['"', '\'', '`', '#']);
    // A backslash before a newline continues a Rust string on the next line without its indent.
    let body = regex!(r"\\\r?\n\s*").replace_all(body, " ");
    let body = regex!(r"\\[nr]").replace_all(&body, "\n");
    let body = regex!(r"\\t").replace_all(&body, " ");
    let body = regex!(r#"\\(["'`\\])"#).replace_all(&body, "$1");
    let body = body.replace("{{", "(").replace("}}", ")");
    let body = match lang {
        Lang::Script => regex!(r"\$\{[^}]*\}").replace_all(&body, "X").into_owned(),
        Lang::Python => {
            regex!(r"%(?:\([^)]*\))?[-#0 +]*\d*(?:\.\d+)?[sdifrgexXc]").replace_all(&body, "X").into_owned()
        }
        _ => body,
    };
    let body = regex!(r"\{[^{}]*\}").replace_all(&body, "X");
    patterns::without_code(&body)
}

/// Whether `text` reads as a sentence or a clause of one, rather than code, a name or a list of words.
fn sentence_shaped(text: &str) -> bool {
    // An identifier has no space, and an expression has an operator that prose does not use.
    if !text.contains(' ') || regex!(r"[=\[\]{}]|::|->|=>").is_match(text) {
        return false;
    }
    let words: Vec<&str> = regex!(r"[A-Za-z][A-Za-z'-]*").find_iter(text).map(|m| m.as_str()).collect();
    words.len() >= 3 && words.iter().any(|word| FUNCTION_WORDS.contains(word))
}

/// Whether the Python literal from `start` to `end` of `text` is a statement on its own, as a docstring is.
///
/// A value on a line of its own inside a call or a concatenation follows a line that leaves it open.
fn statement(text: &str, start: usize, end: usize) -> bool {
    let line_start = text[..start].rfind('\n').map_or(0, |k| k + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |k| end + k);
    let after = text[end..line_end].trim();
    if !text[line_start..start].trim().is_empty() || !(after.is_empty() || after.starts_with('#')) {
        return false;
    }
    let before = text[..line_start].trim_end();
    let previous = before.rsplit('\n').next().unwrap_or_default().split(" #").next().unwrap_or_default().trim_end();
    !previous.ends_with(['(', '[', '{', ',', '\\', '"', '\'', '+', '=', '%'])
}

/// Checks each string literal of the file at `path` that reads as a sentence, and reports the rules that it breaks.
///
/// A file of tests is skipped, and so are a Rust item marked as a test, a Python docstring and a Python string that is
/// a statement of its own.
fn check(rules: &'static Rules, path: &str, text: &str) -> Vec<Found> {
    let Some(lang) = Lang::of_name(path.rsplit('/').next().unwrap_or(path)).filter(|&lang| reads(lang)) else {
        return Vec::new();
    };
    if test_file(path) {
        return Vec::new();
    }
    let mut literals = Vec::new();
    // A Rust item under a `#[test]` or `#[cfg(test)]` attribute is skipped from the attribute to its closing brace.
    // A test item ends at the `}` that brings the depth back to `test_depth`, or at a `;` before its body.
    let (mut depth, mut test_depth, mut attribute) = (0usize, None, false);
    lex::tokens(text, lang, |token| match token {
        Token::Test | Token::CfgTest => attribute |= test_depth.is_none(),
        Token::Punct(b'{', _) => {
            if std::mem::take(&mut attribute) {
                test_depth = Some(depth);
            }
            depth += 1;
        }
        Token::Punct(b'}', _) => {
            depth = depth.saturating_sub(1);
            if test_depth == Some(depth) {
                test_depth = None;
            }
        }
        Token::Punct(b';', _) => attribute = false,
        Token::Punct(..) => {}
        Token::Str(start, end) if !attribute && test_depth.is_none() => literals.push((start, end)),
        Token::Str(..) | Token::Ident(..) => {}
    });
    let docs: BTreeSet<usize> = match lang {
        Lang::Python => docstrings(text, &text.split('\n').collect::<Vec<_>>()).iter().map(|d| d.start).collect(),
        _ => BTreeSet::new(),
    };
    let mut lines = Lines::new(text);
    let mut found = Vec::new();
    for (start, end) in literals {
        let first = lines.at(start);
        let last = first + memchr::memchr_iter(b'\n', &text.as_bytes()[start..end]).count();
        // A docstring's start is the index of its first line of text, on the line of its quotes or the one below.
        if docs.range(first - 1..last).next().is_some() || lang == Lang::Python && statement(text, start, end) {
            continue;
        }
        let body = body(&text[start..end], lang);
        if !sentence_shaped(&body) {
            continue;
        }
        // The indent of a line of a literal is the indent of the code, so it does not mark a block of code. A message
        // often puts each sentence on a line of its own without a full stop, so a capitalized word starts a paragraph.
        let mut lines = Vec::new();
        for line in body.split('\n').map(|line| line.trim_matches(py_space)) {
            if regex!(r"^[A-Z][a-z]").is_match(line) {
                lines.push((first, ""));
            }
            lines.push((first, line));
        }
        for lines in patterns::paragraphs(lines) {
            rules.matches(&Paragraph::new(&lines, false), false, &mut found);
        }
    }
    found
}

/// The check of string literals against the rules of a ruleset's `strings.txt`.
pub struct Check {
    rules: &'static Rules,
    name: String,
    advice: String,
}

/// The lines that report each broken rule of a file, and the names of those rules.
pub type FileReport = (String, BTreeSet<&'static str>);

impl Check {
    pub fn new(ruleset: &Ruleset) -> Result<Check, String> {
        let rules = Rules::parse(ruleset.strings.as_deref().unwrap_or_default(), "strings.txt")?;
        Ok(Check { rules, name: ruleset.name.clone(), advice: ruleset.advice(Kind::Strings).to_string() })
    }

    /// Checks the string literals of the file at `path`, whose text is `text`, and formats a line for each broken rule.
    pub fn file(&self, path: &str, text: &str) -> FileReport {
        let found = check(self.rules, path, text);
        let lines = found.iter().map(|(line, rule, hit, _)| format!("{path}:{line}: reject: {rule}: {hit}\n"));
        (lines.collect(), found.iter().map(|f| f.1).collect())
    }

    /// Joins the reports of every file, and prints the advice of each broken rule and of the ruleset on stderr.
    pub fn finish<'a>(&self, reports: impl Iterator<Item = &'a FileReport>) -> Output {
        let mut out = Output::default();
        let mut names = BTreeSet::new();
        for (lines, found) in reports {
            out.stdout.push_str(lines);
            names.extend(found.iter().copied());
        }
        if !names.is_empty() {
            out.stderr += &format!("Strings of {} found:\n", self.name);
            for name in &names {
                out.stderr += &format!("  {name}: {}\n", self.rules.advice(name));
            }
            out.stderr += &format!("\n{}", self.advice);
        }
        out.failed = !names.is_empty();
        out
    }
}
