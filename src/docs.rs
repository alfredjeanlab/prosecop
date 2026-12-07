//! The check of Rust doc comments, Python docstrings, Markdown and plain text, and the comments of Makefiles,
//! Dockerfiles and TOML files against the rules of a ruleset's `docs.txt`.
//!
//! Each violation is reported with the name of its rule.
//!
//! A Rust doc and a Python docstring are checked for the rules of prose and shape. Markdown, plain text and the
//! comments of Makefiles, Dockerfiles and TOML files are checked for house style. A paragraph of any of them is
//! checked for where its lines break too. A warning never rejects.

use crate::lex::Lang;
use crate::patterns::{Found, Paragraph, Rules, list_item, paragraphs};
use crate::python::docstrings;
use crate::rules::Ruleset;
use crate::{Lines, Output, py_space};

const SENTENCE_WORDS: usize = 30;
const SUMMARY_WORDS: usize = 25;

/// The most words of a last line of a paragraph that is too short, which also has at most [`tail_chars`] characters.
const TAIL_WORDS: usize = 3;

/// The words of four letters that start a clause and may not end a line after a comma, a semicolon or a full stop.
const DANGLING_WORDS: &[&str] = &[
    "also", "been", "both", "does", "each", "else", "even", "from", "have", "into", "just", "must", "once", "only",
    "onto", "over", "some", "such", "than", "that", "them", "then", "they", "this", "upon", "were", "what", "when",
    "will", "with",
];

/// The most characters of a last line of a paragraph that is too short, whose other lines are at most `widest` long.
///
/// A tail is one eighth of the width that the paragraph wraps at, such as 10 for 80 columns and 15 for 120.
fn tail_chars(widest: usize) -> usize {
    (widest / 8).max(10)
}

fn strip(s: &str) -> &str {
    s.trim_matches(py_space)
}

/// The text of a doc comment line, as its kind, `/` or `!`, and its text after one optional space.
fn doc_line(line: &str) -> Option<(char, &str)> {
    let rest = line.trim_start_matches(py_space).strip_prefix("//")?;
    let kind = rest.chars().next().filter(|c| matches!(c, '/' | '!'))?;
    let after = &rest[1..];
    if after.starts_with(['/', '!']) {
        return None;
    }
    Some((kind, after.strip_prefix(' ').unwrap_or(after)))
}

/// A doc comment block, as its kind, the index of its first line, its text lines, the item and its attributes.
type Block<'a> = (char, usize, Vec<&'a str>, &'a str, Vec<&'a str>);

/// The line of `text` that starts at `at`, and the offset of the next line, as `str.split("\n")` splits them.
fn line_at(text: &str, at: usize) -> Option<(&str, usize)> {
    let end = at + memchr::memchr(b'\n', text.as_bytes().get(at..)?).unwrap_or(text.len() - at);
    Some((&text[at..end], end + 1))
}

/// Each doc comment block of `text`, found by searching for `//` rather than by reading lines, since most have none.
fn blocks(text: &str) -> Vec<Block<'_>> {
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
        let (mut attributes, mut depth, mut item) = (Vec::new(), 0i64, "");
        while let Some((l, next)) = line_at(text, at) {
            let stripped = strip(l);
            if depth == 0 && !stripped.starts_with("#[") && !stripped.is_empty() && !stripped.starts_with("//") {
                item = stripped;
                break;
            }
            if stripped.starts_with("#[") || depth != 0 {
                attributes.push(stripped);
                depth += stripped.matches('[').count() as i64 - stripped.matches(']').count() as i64;
            }
            at = next;
        }
        found.push((kind, line, lines, item, attributes));
    }
    found
}

fn classify(kind: char, item: &str, attributes: &[&str]) -> &'static str {
    if kind == '!' {
        return "module";
    }
    if attributes.iter().any(|a| regex!(r"#\[(?:[\w:]+::)?test\]").is_match(a)) && regex!(r"\bfn\b").is_match(item) {
        return "test";
    }
    "item"
}

/// The sentences of `joined`, split as `(?<=[.!?])\s+(?=[A-Z\[("X0-9])` splits it.
fn sentences(joined: &str) -> Vec<&str> {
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

/// The first sixty characters of `s`, quoted.
fn head(s: &str) -> String {
    format!("\"{}…\"", s.chars().take(60).collect::<String>())
}

/// Adds to `found` each break between `lines` of a wrapped paragraph that a reader trips over.
///
/// - A last line is too short where it has at most [`TAIL_WORDS`] words and [`tail_chars`] characters and goes on
///   with the sentence of the line before it.
/// - A line before the last that ends with a short word after a comma, a semicolon or a full stop parts the word from
///   the clause that it starts. A short word has at most three letters or is one of [`DANGLING_WORDS`].
///
/// A paragraph with a line of a doctest is not checked, because the output of an example is not wrapped.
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

/// Each broken rule of a doc, whose `lines` pair a line number with their text.
///
/// The first sentence of a doc has at most [`SUMMARY_WORDS`] words, unless `what` is `module`.
fn check_block(rules: &'static Rules, what: &str, lines: &[(usize, &str)]) -> Vec<Found> {
    let mut found = Vec::new();
    for (n, lines) in paragraphs(lines.iter().copied()).iter().enumerate() {
        let first = lines[0].0;
        wrapping(lines, &mut found);
        let paragraph = Paragraph::new(lines, false);
        let all = sentences(paragraph.text());
        if n == 0 && all.len() > 1 && list_item(lines[0].1).is_none() {
            found.push((first, "summary", "the first paragraph must be one sentence".into(), true));
        }
        for (m, s) in all.iter().enumerate() {
            let words = s.split(py_space).filter(|w| !w.is_empty()).count();
            if n == 0 && m == 0 && what != "module" && words > SUMMARY_WORDS {
                let message = format!("the first sentence must be at most {SUMMARY_WORDS} words, not {words}");
                found.push((first, "summary", message, true));
            } else if words > SENTENCE_WORDS {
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

/// The prose of docstring lines `text` as (line offset, line), without section headings and references, and an
/// entry's name dropped from its first line.
fn sections(text: &[String]) -> Vec<(usize, String)> {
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

fn check_python(rules: &'static Rules, path: &str, source: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let test_module = regex!(r"(^|/)(tests?/|test_[^/]*\.py$|tests\.py$)").is_match(path);
    let source_lines: Vec<&str> = source.split('\n').collect();
    for doc in docstrings(source, &source_lines) {
        if doc.kind == '!' && test_module {
            let message = "a test module may not have a module docstring".into();
            found.push((doc.start + 1, "test module doc", message, true));
            continue;
        }
        let prose = sections(&doc.text);
        let lines: Vec<(usize, &str)> = prose.iter().map(|(k, line)| (doc.start + k + 1, line.as_str())).collect();
        found.extend(check_block(rules, classify(doc.kind, "", &[]), &lines));
    }
    found
}

fn check_markdown(rules: &'static Rules, text: &str) -> Vec<Found> {
    check_prose(rules, (1..).zip(text.split('\n').map(|l| if l.starts_with('#') { "" } else { l })))
}

/// The comments of a Makefile, a Dockerfile or a TOML file, as a number and a text for each line of `text`.
///
/// - A comment is a line whose first character other than whitespace is `#`, without its run of `#` and one space.
/// - A Makefile line outside a recipe may end with a comment, which starts at a `#` after whitespace.
/// - A TOML line may end with a comment, which starts at a `#` outside a string.
/// - A line of code is empty, so that it ends a paragraph of comments.
/// - A Dockerfile's parser directives and a shebang are not prose, so they are empty too.
///
/// A comment after code starts a paragraph, because the comment of the line above it is about other code.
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

/// The offset after the `#` that starts the comment of a TOML `line`, outside its strings.
///
/// The delimiter of a multi-line string that is still open after `line` is kept in `open` for the next line.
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

/// The end of the TOML string that `close` ends, from `i` of `line` inside it, or `None` where the line ends first.
///
/// A backslash escapes the next character of a basic string, which `"` or `"""` quotes.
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

/// Each broken rule of house style in the paragraphs of `lines`, which pair a line number with its text.
fn check_prose<'a>(rules: &'static Rules, lines: impl IntoIterator<Item = (usize, &'a str)>) -> Vec<Found> {
    let mut found = Vec::new();
    for lines in paragraphs(lines) {
        wrapping(&lines, &mut found);
        rules.matches(&Paragraph::new(&lines, true), true, &mut found);
    }
    found
}

fn check_rust(rules: &'static Rules, path: &str, text: &str) -> Vec<Found> {
    let test_module = format!("/{path}").contains("/tests/") || path.ends_with("tests.rs");
    let mut found = Vec::new();
    for (kind, start, block, item, attributes) in blocks(text) {
        if kind == '!' && test_module {
            found.push((start + 1, "test module doc", "a test module may not have a module doc".into(), true));
            continue;
        }
        match classify(kind, item, &attributes) {
            "test" => found.push((start + 1, "test doc", "a #[test] function may not have a doc comment".into(), true)),
            what => found.extend(check_block(rules, what, &(start + 1..).zip(block).collect::<Vec<_>>())),
        }
    }
    found
}

/// The lines that report each broken rule of the file at `path`, and whether one of them rejects it.
fn check(rules: &'static Rules, path: &str, text: &str) -> (String, bool) {
    let mut found = match Lang::of_name(path.rsplit('/').next().unwrap_or(path)) {
        Some(Lang::Python) => check_python(rules, path, text),
        Some(Lang::Prose) => check_markdown(rules, text),
        Some(Lang::Rust) => check_rust(rules, path, text),
        Some(lang @ (Lang::Make | Lang::Docker | Lang::Toml)) => check_prose(rules, comments(text, lang)),
        _ => return (String::new(), false),
    };
    found.sort_by_key(|f| f.0);
    let mut out = String::new();
    for (line, rule, message, rejects) in &found {
        let verdict = if *rejects { "reject" } else { "warn" };
        out.push_str(&format!("{path}:{line}: {verdict}: {rule}: {message}\n"));
    }
    (out, found.iter().any(|f| f.3))
}

/// Whether the docs of a file of `lang` are checked, which are its doc comments, docstrings, prose or comments.
pub fn reads(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Python | Lang::Prose | Lang::Make | Lang::Docker | Lang::Toml)
}

/// The check of docs against the rules of a ruleset's `docs.txt`.
pub struct Check {
    rules: &'static Rules,
}

impl Check {
    pub fn new(ruleset: &Ruleset) -> Result<Check, String> {
        Ok(Check { rules: Rules::parse(ruleset.docs.as_deref().unwrap_or_default(), "docs.txt")? })
    }

    /// The lines that report each broken rule of the file at `path` with `text`, and whether one of them rejects it.
    pub fn file(&self, path: &str, text: &str) -> (String, bool) {
        check(self.rules, path, text)
    }

    /// The report of the results of every file, in order of path.
    pub fn finish<'a>(&self, results: impl Iterator<Item = &'a (String, bool)>) -> Output {
        let mut out = Output::default();
        for (lines, rejects) in results {
            out.stdout.push_str(lines);
            out.failed |= rejects;
        }
        out
    }
}
