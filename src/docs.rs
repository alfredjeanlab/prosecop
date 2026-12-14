//! The check of Rust doc comments, Python docstrings, Markdown and plain text, and the comments of Makefiles,
//! Dockerfiles and TOML files against the rules of a ruleset's `docs.txt`.
//!
//! Each violation is reported with the name of its rule.
//!
//! A Rust doc and a Python docstring are checked for the rules of prose, and [`crate::shape`] checks their shape.
//! Markdown, plain text and the comments of Makefiles, Dockerfiles and TOML files are checked for house style.
//!
//! A paragraph of any of them is checked for where its lines break too. A warning never rejects.

use std::collections::BTreeSet;

use crate::lex::Lang;
use crate::patterns::{Found, Paragraph, Rules, list_item, paragraphs};
use crate::python::docstrings;
use crate::rules::{Kind, Ruleset};
use crate::{Lines, Output, py_space};

const SENTENCE_WORDS: usize = 30;

/// The most words of a last line of a paragraph that is too short, which also has at most [`tail_chars`] characters.
const TAIL_WORDS: usize = 3;

/// The words of four letters that start a clause and may not end a line after a comma, a semicolon or a full stop.
const DANGLING_WORDS: &[&str] = &[
    "also", "been", "both", "does", "each", "else", "even", "from", "have", "into", "just", "must", "once", "only",
    "onto", "over", "some", "such", "than", "that", "them", "then", "they", "this", "upon", "were", "what", "when",
    "will", "with",
];

/// Scales `widest`, the widest line of a paragraph, to the most characters of a last line that is too short.
///
/// The limit is an eighth of `widest`, but at least 10.
fn tail_chars(widest: usize) -> usize {
    (widest / 8).max(10)
}

fn strip(s: &str) -> &str {
    s.trim_matches(py_space)
}

/// Splits a line of a Rust doc comment into its kind, `/` or `!`, and its text after one space.
///
/// It returns `None` for any other line, including one of four slashes or more, which Rust takes as a plain comment.
fn doc_line(line: &str) -> Option<(char, &str)> {
    let rest = line.trim_start_matches(py_space).strip_prefix("//")?;
    let kind = rest.chars().next().filter(|c| matches!(c, '/' | '!'))?;
    let after = &rest[1..];
    if after.starts_with(['/', '!']) {
        return None;
    }
    Some((kind, after.strip_prefix(' ').unwrap_or(after)))
}

/// A run of doc comment lines of one kind, `/` or `!`, with the index of the first line.
pub type Block<'a> = (char, usize, Vec<&'a str>);

/// Splits off the line that starts at `at` of `text` without its line break, and gives the offset of the next line.
fn line_at(text: &str, at: usize) -> Option<(&str, usize)> {
    let end = at + memchr::memchr(b'\n', text.as_bytes().get(at..)?).unwrap_or(text.len() - at);
    Some((&text[at..end], end + 1))
}

/// Finds each block of doc comments in the Rust source `text`, which is a run of lines of one kind.
///
/// A doc comment must start its line, so a `///` after code or in a string literal does not start a block.
pub fn blocks(text: &str) -> Vec<Block<'_>> {
    let b = text.as_bytes();
    let (mut found, mut from, mut numbers) = (Vec::new(), 0, Lines::new(text));
    while let Some(k) = b.get(from..).and_then(|rest| memchr::memmem::find(rest, b"//")) {
        let mut at = memchr::memrchr(b'\n', &b[..from + k]).map_or(0, |i| i + 1);
        let Some((first, next)) = line_at(text, at) else { break };
        let Some((kind, _)) = doc_line(first) else {
            from = next;
            continue;
        };
        let line = numbers.at(at) - 1;
        let mut lines = Vec::new();
        while let Some((doc, next)) = line_at(text, at).and_then(|(l, n)| Some((doc_line(l)?, n)))
            && doc.0 == kind
        {
            lines.push(doc.1);
            at = next;
        }
        from = at;
        found.push((kind, line, lines));
    }
    found
}

/// Splits the text of a paragraph into sentences, without any that is only whitespace.
///
/// A sentence ends at a `.`, `!` or `?` before whitespace and a capital letter, a digit, `[`, `(` or `"`. A full stop
/// before a word in lower case does not end one.
pub fn sentences(joined: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let (mut from, mut i) = (0, 0);
    let b = joined.as_bytes();
    while let Some(k) = memchr::memchr3(b'.', b'!', b'?', &b[i..]) {
        let end = i + k + 1;
        let next = joined[end..].trim_start_matches(py_space);
        let after = joined.len() - next.len();
        if after > end && next.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "[(\"".contains(c))
        {
            found.push(&joined[from..end]);
            from = after;
        }
        i = after.max(end);
    }
    found.push(&joined[from..]);
    found.retain(|s| !strip(s).is_empty());
    found
}

/// Quotes the first 60 characters of `s` with an ellipsis, so that a message shows where its sentence starts.
fn head(s: &str) -> String {
    format!("\"{}…\"", s.chars().take(60).collect::<String>())
}

/// Adds to `found` each break between `lines` of a wrapped paragraph that a reader trips over.
///
/// - A last line is too short where it has at most [`TAIL_WORDS`] words and [`tail_chars`] characters and
///   continues the sentence of the previous line.
/// - A line before the last that ends with a short word after a comma, a semicolon or a full stop parts the word from
///   the clause that it starts. A short word has at most three letters or is one of [`DANGLING_WORDS`].
///
/// A paragraph with a doctest is not checked so that its output keeps its own line breaks.
fn wrapping(lines: &[(usize, &str)], found: &mut Vec<Found>) {
    if lines.iter().any(|line| line.1.starts_with(">>>")) {
        return;
    }
    let [.., (m, previous), (n, last)] = lines else { return };
    if let Some(word) = regex!(r"[,;.]\s+([A-Za-z]{1,4})$").captures(previous).map(|c| c.get(1).unwrap()) {
        // The full stop of a marker such as `1.` starts a list item, and a line that starts with a marker such as `(2)`
        // is the next case of a list, so either break is on purpose.
        let marker = list_item(previous).is_some_and(|end| word.start() <= end);
        let short = word.len() < 4 || DANGLING_WORDS.contains(&word.as_str().to_ascii_lowercase().as_str());
        // The word moves only where the last line, with it and a space, is no longer than the line that it leaves.
        let fits = last.chars().count() + 1 + word.len() <= previous.chars().count();
        if short && fits && !marker && !regex!(r"^\(?\w{1,2}\)\s").is_match(last) {
            let message = format!("Move this \"{}\" to the beginning of the next line.", word.as_str());
            found.push((*m, "dangling word", message, true));
        }
    }
    let words = last.split(py_space).filter(|w| !w.is_empty()).count();
    if words <= TAIL_WORDS
        && last.chars().count() <= tail_chars(lines.iter().map(|line| line.1.chars().count()).max().unwrap_or(0))
        && wrapped(last)
        && wrapped(previous)
        && !previous.ends_with(['.', '!', '?', ':'])
    {
        let message = match lines.len() {
            2 => "Shorten the previous line so that it fits cleanly on one line.",
            _ => "Shorten this paragraph so that it fits cleanly on one fewer lines.",
        };
        found.push((*n, "short tail", message.into(), true));
    }
}

/// Whether `line` is prose that wraps, rather than markup such as HTML, a heading or a link definition.
fn wrapped(line: &str) -> bool {
    line.contains(char::is_alphabetic) && !line.starts_with(['<', '#']) && !regex!(r"^\[[^\]]+\]:").is_match(line)
}

/// Checks each paragraph of a Rust doc or a Python docstring, whose `lines` pair a line number with their text.
///
/// Besides the rules of `rules`, a paragraph is checked for its line breaks, for a sentence of more than
/// [`SENTENCE_WORDS`] words and for a sentence that repeats "each". A broken rule of a sentence is reported on the
/// first line of its paragraph.
fn check_block(rules: &'static Rules, lines: &[(usize, &str)]) -> Vec<Found> {
    let mut found = Vec::new();
    for lines in paragraphs(lines.iter().copied()) {
        let first = lines[0].0;
        wrapping(&lines, &mut found);
        let paragraph = Paragraph::new(&lines, false);
        for s in sentences(paragraph.text()) {
            let words = s.split(py_space).filter(|w| !w.is_empty()).count();
            if words > SENTENCE_WORDS {
                let message = format!("a sentence must be at most {SENTENCE_WORDS} words, not {words}: {}", head(s));
                found.push((first, "long sentence", message, true));
            }
            if regex!(r"(?i)\beach\b").find_iter(s).count() > 1 {
                let message = format!("a sentence may not repeat \"each\": {}", head(s));
                found.push((first, "each chain", message, true));
            }
        }
        rules.matches(&paragraph, false, &mut found);
    }
    found
}

/// Turns the lines of a docstring into the lines of its prose, each with the index of the line that it comes from.
///
/// - A heading such as `Returns:` or `Parameters:` is an empty line, which ends a paragraph.
/// - An entry of a section such as `    name: text` is an empty line and then its text, so each entry is a paragraph.
/// - A line of the section `Notes` stays whole, and the section `References` is left out.
pub fn sections(text: &[String]) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    let mut section: Option<&str> = None;
    for (k, line) in text.iter().enumerate() {
        if let Some(heading) =
            line.strip_suffix(':').filter(|h| matches!(*h, "Parameters" | "Returns" | "Notes" | "References"))
        {
            section = Some(heading);
            lines.push((k, String::new()));
        } else if section.is_none() {
            lines.push((k, line.clone()));
        } else if section == Some("References") {
            continue;
        } else if let Some(entry) =
            regex!(r"^    \*{0,2}\w+:(?: (.*))?$").captures(line).filter(|_| section != Some("Notes"))
        {
            lines.push((k, String::new()));
            lines.push((k, entry.get(1).map_or("", |m| m.as_str()).to_string()));
        } else {
            lines.push((k, strip(line).to_string()));
        }
    }
    lines
}

fn check_python(rules: &'static Rules, source: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let source_lines: Vec<&str> = source.split('\n').collect();
    for doc in docstrings(source, &source_lines) {
        let prose = sections(&doc.text);
        let lines: Vec<(usize, &str)> = prose.iter().map(|(k, line)| (doc.start + k + 1, line.as_str())).collect();
        found.extend(check_block(rules, &lines));
    }
    found
}

fn check_markdown(rules: &'static Rules, text: &str) -> Vec<Found> {
    check_prose(rules, (1..).zip(text.split('\n').map(|l| if l.starts_with('#') { "" } else { l })))
}

/// Blanks out all but the comments of a Makefile, a Dockerfile or a TOML file, and pairs each line with its number.
///
/// - A line without a comment is an empty line, so that it ends a paragraph.
/// - A comment after code on its line is a paragraph of its own.
/// - A line that starts with `#!` is not a comment, and neither is a parser directive at the top of a Dockerfile.
fn comments(text: &str, lang: Lang) -> Vec<(usize, &str)> {
    // Docker reads parser directives only in the comments before any other line.
    let mut header = lang == Lang::Docker;
    let mut open = None;
    let lines = text.split('\n').map(|line| {
        let start = match line.trim_start_matches(py_space).strip_prefix('#') {
            _ if lang == Lang::Toml => toml_comment(line.as_bytes(), &mut open),
            Some(rest) => {
                header &= regex!(r"(?i)^\s*(?:syntax|escape|check)\s*=").is_match(rest);
                (!header && !rest.starts_with('!')).then_some(line.len() - rest.len())
            }
            None => {
                header = false;
                let code = lang == Lang::Make && !line.starts_with('\t');
                code.then(|| regex!(r"[ \t]#").find(line).map(|m| m.end())).flatten()
            }
        };
        let Some(start) = start else { return vec![""] };
        let rest = line[start..].trim_start_matches('#');
        let comment = rest.strip_prefix(' ').unwrap_or(rest);
        match line[..start].trim_start_matches(py_space).trim_start_matches('#') {
            "" => vec![comment],
            _ => vec!["", comment],
        }
    });
    let mut numbered = Vec::new();
    for (n, texts) in (1..).zip(lines) {
        numbered.extend(texts.into_iter().map(|text| (n, text)));
    }
    numbered
}

/// Finds the offset after the `#` that starts the comment of a line of TOML, or `None` where it does not have one.
///
/// A `#` inside a string does not start a comment. `open` is the closing quotes of a multiline string that is open at
/// the start of the line, and is updated for the next line.
fn toml_comment(line: &[u8], open: &mut Option<&'static [u8]>) -> Option<usize> {
    let mut i = 0;
    if let Some(close) = *open {
        i = toml_string_end(line, 0, close)?;
        *open = None;
    }
    loop {
        let k = i + memchr::memchr3(b'#', b'"', b'\'', &line[i..])?;
        let close: &'static [u8] = match (line[k], line[k..].starts_with(&[line[k]; 3])) {
            (b'#', _) => return Some(k + 1),
            (b'"', true) => b"\"\"\"",
            (b'"', false) => b"\"",
            (_, true) => b"\'\'\'",
            (_, false) => b"\'",
        };
        i = toml_string_end(line, k + close.len(), close).or_else(|| {
            *open = (close.len() == 3).then_some(close);
            None
        })?;
    }
}

/// Finds the offset after `close`, the quotes that end a TOML string from `i` of `line`.
///
/// It returns `None` where the string goes on past the line.
///
/// A backslash escapes the next character only in a string of double quotes, since a literal string has no escapes.
fn toml_string_end(line: &[u8], mut i: usize, close: &[u8]) -> Option<usize> {
    loop {
        let rest = line.get(i..)?;
        let k = i + if close[0] == b'"' { memchr::memchr2(b'"', b'\\', rest) } else { memchr::memchr(b'\'', rest) }?;
        if line[k] == b'\\' {
            i = k + 2;
        } else if line[k..].starts_with(close) {
            return Some(k + close.len());
        } else {
            i = k + 1;
        }
    }
}

/// Checks each paragraph of Markdown, plain text or comments, whose `lines` pair a line number with their text.
///
/// A paragraph is checked for its line breaks and for the rules that Markdown is checked for, and a span in double
/// quotes is the word `X`.
fn check_prose<'a>(rules: &'static Rules, lines: impl IntoIterator<Item = (usize, &'a str)>) -> Vec<Found> {
    let mut found = Vec::new();
    for lines in paragraphs(lines) {
        wrapping(&lines, &mut found);
        rules.matches(&Paragraph::new(&lines, true), true, &mut found);
    }
    found
}

fn check_rust(rules: &'static Rules, text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    for (_, start, block) in blocks(text) {
        found.extend(check_block(rules, &(start + 1..).zip(block).collect::<Vec<_>>()));
    }
    found
}

/// Checks the docs of the file at `path` by its language, or reports nothing where its language does not have docs.
fn check(rules: &'static Rules, path: &str, text: &str) -> FileReport {
    let found = match Lang::from_name(path.rsplit('/').next().unwrap_or(path)) {
        Some(Lang::Python) => check_python(rules, text),
        Some(Lang::Prose) => check_markdown(rules, text),
        Some(Lang::Rust) => check_rust(rules, text),
        Some(lang @ (Lang::Make | Lang::Docker | Lang::Toml)) => check_prose(rules, comments(text, lang)),
        _ => return FileReport::default(),
    };
    FileReport::new(path, found)
}

impl FileReport {
    /// Formats a line for each broken rule of `found` in the file at `path`, in the order of their lines.
    pub fn new(path: &str, mut found: Vec<Found>) -> FileReport {
        found.sort_by_key(|f| f.0);
        let mut out = String::new();
        for (line, rule, message, rejects) in &found {
            let verdict = if *rejects { "reject" } else { "warn" };
            out.push_str(&format!("{path}:{line}: {verdict}: {rule}: {message}\n"));
        }
        FileReport { lines: out, rules: found.iter().map(|f| f.1).collect(), rejects: found.iter().any(|f| f.3) }
    }

    /// Appends the lines of `reports` to the stdout of `out`, and fails it where any of them rejects.
    pub fn join<'a>(reports: impl Iterator<Item = &'a FileReport>, out: &mut Output) {
        for report in reports {
            out.stdout.push_str(&report.lines);
            out.failed |= report.rejects;
        }
    }
}

/// The lines that report each broken rule of a file, the names of those rules, and whether one of them rejects it.
#[derive(Default)]
pub struct FileReport {
    lines: String,
    rules: BTreeSet<&'static str>,
    rejects: bool,
}

/// Whether the docs of a file of `lang` are checked, which are its doc comments, docstrings, prose or comments.
pub fn reads(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Python | Lang::Prose | Lang::Make | Lang::Docker | Lang::Toml)
}

/// The check of docs against the rules of a ruleset's `docs.txt`.
pub struct Check {
    rules: &'static Rules,
    name: String,
    advice: String,
}

impl Check {
    /// Builds the check from the rules of the `docs.txt` of `ruleset`, or from no rules where it does not have one.
    pub fn new(ruleset: &Ruleset) -> Result<Check, String> {
        let rules = Rules::parse(ruleset.docs.as_deref().unwrap_or_default(), "docs.txt")?;
        Ok(Check { rules, name: ruleset.name.clone(), advice: ruleset.advice(Kind::Docs).to_string() })
    }

    /// Checks the docs of the file at `path`, whose text is `text`.
    pub fn file(&self, path: &str, text: &str) -> FileReport {
        check(self.rules, path, text)
    }

    /// Joins the reports of every file, and prints on stderr the advice of each rule that they break, then the advice
    /// of the ruleset's `docs-advice.txt`.
    ///
    /// A warning does not fail the output, and a rule without advice is not listed.
    pub fn finish<'a>(&self, reports: impl Iterator<Item = &'a FileReport>) -> Output {
        let mut out = Output::default();
        let mut names = BTreeSet::new();
        for report in reports {
            out.stdout.push_str(&report.lines);
            out.failed |= report.rejects;
            names.extend(report.rules.iter().copied());
        }
        let found = !names.is_empty();
        let advice: Vec<(&str, &str)> =
            names.into_iter().map(|name| (name, self.rules.advice(name))).filter(|(_, a)| !a.is_empty()).collect();
        if !advice.is_empty() || found && !self.advice.is_empty() {
            out.stderr += &format!("Docs of {} found:\n", self.name);
            for (name, advice) in advice {
                out.stderr += &format!("  {name}: {advice}\n");
            }
        }
        if found && !self.advice.is_empty() {
            out.stderr += &format!("\n{}", self.advice);
        }
        out
    }
}
