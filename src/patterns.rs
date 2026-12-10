//! The rules found by pattern in prose, and the paragraphs of docs, comments and strings that they match.
//!
//! A rule is matched against a whole paragraph, so a match may cross the break between two lines. A paragraph has
//! each run of whitespace as one space, so a space in a pattern matches a line break too.
//!
//! The groups of a rule are sets of strings, found from its pattern, such that every match has a string of each
//! group. A rule runs its pattern only on a paragraph that has a string of each of its groups.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use fancy_regex::Regex as Fancy;
use regex::{Captures, Regex};
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::py_space;

/// The most strings that the parts of a pattern may spell together, past which each part is a group of its own.
const CROSS_LIMIT: usize = 64;

/// The most groups that a rule searches for, which are the ones whose strings are longest.
const GROUP_LIMIT: usize = 2;

/// The mark of a line break inside a span that stands as one word, which counts as a break but not as a space.
const BREAK: char = '\0';

/// A rule found by pattern, which rejects or only warns.
///
/// A rule that only warns finds a broken rule often enough to look at, but too loosely to reject.
#[derive(Default)]
struct Rule {
    name: String,
    rejects: bool,
    /// Whether Markdown and plain text are checked for this rule, and not only docs.
    markdown: bool,
    pattern: String,
    /// What to do about a match, which a check that reports advice prints once for the rule.
    advice: String,
    /// The pattern without its lookaheads, which finds a paragraph worth matching faster.
    superset: Option<Regex>,
    /// The pattern, where it has a lookahead, compiled where a paragraph first needs it.
    ///
    /// Compiling one takes longer than checking most files.
    exact: OnceLock<Fancy>,
    lookahead: bool,
    /// The index of each group of strings that every match has one string of.
    groups: Vec<usize>,
}

/// The rules of a rules file, with the search for the strings of their groups.
pub struct Rules {
    rules: Vec<Rule>,
    search: AhoCorasick,
    /// The group of each string of the search.
    string_groups: Vec<usize>,
    group_count: usize,
}

/// A broken rule, as its line, the rule, the message and whether it rejects.
pub type Found = (usize, &'static str, String, bool);

impl Rules {
    /// The rules of `text`, in the format that `claude@5/docs.txt` describes, kept for the rest of the process.
    ///
    /// A rule's name lives as long as each broken rule found, which outlives one file's check.
    pub fn parse(text: &str, file: &str) -> Result<&'static Rules, String> {
        let (mut rules, mut values) = (Vec::<Rule>::new(), Vec::<(String, String)>::new());
        for (n, line) in text.lines().enumerate().map(|(n, l)| (n + 1, l.trim_start())) {
            let error = |message: &str| format!("{file}:{n}: {message}");
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.trim_end().strip_suffix(']')) {
                rules.push(Rule { name: name.to_string(), rejects: true, ..Rule::default() });
                continue;
            }
            let (key, value) = line.split_once(" = ").ok_or_else(|| error("expected `KEY = VALUE`"))?;
            let value = value.trim_end();
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
            let value = substitute(value, &values).map_err(|e| error(&e))?;
            if let Some(name) = key.strip_prefix("let ") {
                values.push((name.trim().to_string(), value));
                continue;
            }
            let rule = rules.last_mut().ok_or_else(|| error("a field must follow a `[NAME]`"))?;
            match (key.trim(), value.as_str()) {
                ("verdict", "reject" | "warn") => rule.rejects = value == "reject",
                ("markdown", "true" | "false") => rule.markdown = value == "true",
                ("pattern", _) => rule.pattern = value,
                // An advice is printed after its rule's name, so each line after a `\n` is indented under the name.
                ("advice", _) => rule.advice = value.replace("\\n", "\n    "),
                ("words", _) => return Err(error("the words of a rule come from its pattern, so delete this line")),
                (key, _) => return Err(error(&format!("unknown field or value: {key} = {value}"))),
            }
        }
        let (mut strings, mut group_count) = (Vec::new(), 0);
        for rule in &mut rules {
            let error = |e: &dyn std::fmt::Display| format!("{file}: [{}]: {e}", rule.name);
            if rule.pattern.is_empty() {
                return Err(error(&"a rule needs a pattern"));
            }
            let superset = without_lookahead(&rule.pattern);
            rule.superset = Some(Regex::new(&superset).map_err(|e| error(&e))?);
            // Only the syntax of a pattern with a lookahead is checked here, since compiling it takes longer than
            // checking most files, and the superset compiles the rest of it.
            rule.lookahead = rule.pattern.contains("(?!");
            if rule.lookahead {
                fancy_regex::Expr::parse_tree(&rule.pattern).map_err(|e| error(&e))?;
            }
            let hir = regex_syntax::parse(&superset).map_err(|e| error(&e))?;
            for group in selective(need(&hir).groups()) {
                strings.extend(group.into_iter().map(|string| (string, group_count)));
                rule.groups.push(group_count);
                group_count += 1;
            }
        }
        let search = AhoCorasick::builder().ascii_case_insensitive(true).build(strings.iter().map(|s| &s.0));
        let search = search.map_err(|e| format!("{file}: {e}"))?;
        let string_groups = strings.into_iter().map(|s| s.1).collect();
        Ok(Box::leak(Box::new(Rules { rules, search, string_groups, group_count })))
    }

    /// The name of each rule that runs its pattern on every paragraph, since its pattern has no string to search for.
    #[cfg(test)]
    pub fn names_without_groups(&self) -> Vec<&str> {
        self.rules.iter().filter(|rule| rule.groups.is_empty()).map(|rule| rule.name.as_str()).collect()
    }

    /// The advice of the rule named `name`, which is empty where the rule gives none.
    pub fn advice(&self, name: &str) -> &str {
        self.rules.iter().find(|rule| rule.name == name).map_or("", |rule| rule.advice.as_str())
    }

    /// Adds to `found` every match of these rules in `paragraph`, at the line where the match starts.
    ///
    /// Where `markdown`, only the rules that Markdown is checked for are matched.
    pub fn matches(&'static self, paragraph: &Paragraph, markdown: bool, found: &mut Vec<Found>) {
        let text = paragraph.text.as_str();
        let mut present = vec![false; self.group_count];
        for hit in self.search.find_overlapping_iter(text) {
            present[self.string_groups[hit.pattern().as_usize()]] = true;
        }
        let first = found.len();
        for rule in &self.rules {
            if markdown && !rule.markdown || !rule.groups.iter().all(|&g| present[g]) {
                continue;
            }
            let superset = rule.superset.as_ref().unwrap();
            let hits: Vec<(usize, &str)> = match rule.lookahead {
                true if !superset.is_match(text) => continue,
                true => {
                    let exact = rule.exact.get_or_init(|| Fancy::new(&rule.pattern).unwrap());
                    exact.find_iter(text).filter_map(Result::ok).map(|m| (m.start(), m.as_str())).collect()
                }
                false => superset.find_iter(text).map(|m| (m.start(), m.as_str())).collect(),
            };
            let report = |(at, hit)| (paragraph.line(at), rule.name.as_str(), format!("\"{hit}\""), rule.rejects);
            found.extend(hits.into_iter().map(report));
        }
        found[first..].sort_by_key(|f| f.0);
    }
}

/// `value` with each `{NAME}` of `values` replaced by its value.
///
/// A brace before a letter cannot start a repetition of a regular expression, so a `{NAME}` stands for a value.
fn substitute(value: &str, values: &[(String, String)]) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let name = rest[at + 1..].split('}').next().filter(|n| n.starts_with(|c: char| c.is_ascii_alphabetic()));
        match name.filter(|_| rest[at + 1..].contains('}')) {
            Some(name) => {
                let (_, text) = values.iter().find(|(n, _)| n == name).ok_or(format!("{{{name}}} is not defined"))?;
                out.push_str(text);
                rest = &rest[at + name.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[at + 1..];
            }
        }
    }
    Ok(out + rest)
}

/// `pattern` without its negative lookaheads, which matches wherever `pattern` matches.
fn without_lookahead(pattern: &str) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(at) = rest.find("(?!") {
        out.push_str(&rest[..at]);
        let mut depth = 0;
        let end = rest[at..]
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .map_or(rest.len(), |(k, _)| at + k + 1);
        rest = &rest[end..];
    }
    out + rest
}

/// Strings, one of which a match has.
type Group = BTreeSet<Vec<u8>>;

/// What every match of a pattern has in the text of a paragraph.
///
/// Each string is in lower case where it is ASCII, since the search for it ignores the case of ASCII.
enum Need {
    /// Every match is one of these strings.
    Exact(Group),
    /// Every match has a string of each group.
    Has(Vec<Group>),
}

impl Need {
    /// The groups of strings that every match has one of, without a group that the empty string is in.
    ///
    /// A string that has another string of its group in it is left out, since a paragraph with it has the other.
    fn groups(self) -> Vec<Group> {
        let groups = match self {
            Need::Exact(strings) => vec![strings],
            Need::Has(groups) => groups,
        };
        let groups = groups.into_iter().filter(|group| !group.contains(&Vec::new()));
        groups
            .map(|group| {
                let mut strings: Vec<Vec<u8>> = group.into_iter().collect();
                strings.sort_by_key(Vec::len);
                let mut minimal: Vec<Vec<u8>> = Vec::new();
                for string in strings {
                    if !minimal.iter().any(|shorter| memchr::memmem::find(&string, shorter).is_some()) {
                        minimal.push(string);
                    }
                }
                minimal.into_iter().collect()
            })
            .collect()
    }
}

/// The length of the shortest string of `group`, which is longest where the group matches nothing.
fn shortest(group: &Group) -> usize {
    group.iter().map(Vec::len).min().unwrap_or(usize::MAX)
}

/// The groups of `groups` that are worth searching for, best first.
///
/// - A group of longer strings is better, since it is found in fewer paragraphs.
/// - A group of strings with fewer than three bytes is found almost everywhere, so it is kept only as a last resort.
fn selective(mut groups: Vec<Group>) -> Vec<Group> {
    groups.sort_by_key(|group| (Reverse(shortest(group)), group.len()));
    groups.dedup();
    let long = groups.iter().take_while(|group| shortest(group) >= 3).count().min(GROUP_LIMIT);
    let short = groups.first().is_some_and(|group| shortest(group) >= 2);
    groups.truncate(if long > 0 { long } else { usize::from(short) });
    groups
}

/// The set of the empty string, which every match has.
fn empty() -> Group {
    BTreeSet::from([Vec::new()])
}

/// What every match of `hir` has.
fn need(hir: &Hir) -> Need {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => Need::Exact(empty()),
        HirKind::Literal(literal) => Need::Exact(BTreeSet::from([literal.0.to_ascii_lowercase()])),
        HirKind::Class(class) => characters(class).map_or(Need::Has(Vec::new()), Need::Exact),
        HirKind::Capture(capture) => need(&capture.sub),
        HirKind::Repetition(repetition) => match need(&repetition.sub) {
            // A paragraph has no run of spaces, so a repeated space matches only one space.
            Need::Exact(mut strings) if repetition.max == Some(1) || strings.iter().all(|s| s == b" ") => {
                if repetition.min == 0 {
                    strings.insert(Vec::new());
                }
                Need::Exact(strings)
            }
            _ if repetition.min == 0 => Need::Has(Vec::new()),
            Need::Exact(strings) => Need::Has(vec![strings]),
            has => has,
        },
        HirKind::Concat(parts) => {
            let (mut groups, mut run) = (Vec::new(), empty());
            for part in parts {
                match need(part) {
                    Need::Exact(strings) if run.len() * strings.len() <= CROSS_LIMIT => {
                        run = run.iter().flat_map(|a| strings.iter().map(move |b| [&a[..], b].concat())).collect();
                    }
                    Need::Exact(strings) => groups.push(std::mem::replace(&mut run, strings)),
                    Need::Has(more) => {
                        groups.push(std::mem::replace(&mut run, empty()));
                        groups.extend(more);
                    }
                }
            }
            if groups.is_empty() {
                return Need::Exact(run);
            }
            groups.push(run);
            Need::Has(groups)
        }
        HirKind::Alternation(branches) => {
            let needs: Vec<Need> = branches.iter().map(need).collect();
            let mut strings = Group::new();
            for need in &needs {
                match need {
                    Need::Exact(more) => strings.extend(more.iter().cloned()),
                    Need::Has(_) => return either(needs),
                }
            }
            Need::Exact(strings)
        }
    }
}

/// What every match of one of `branches` has, which is the best group of each branch.
fn either(branches: Vec<Need>) -> Need {
    let mut strings = Group::new();
    for branch in branches {
        let groups = branch.groups();
        match groups.into_iter().min_by_key(|group| (Reverse(shortest(group)), group.len())) {
            Some(group) => strings.extend(group),
            None => return Need::Has(Vec::new()),
        }
    }
    Need::Has(vec![strings])
}

/// The strings of one character that `class` matches in a paragraph, or `None` where they are too many to list.
fn characters(class: &Class) -> Option<Group> {
    let mut strings = Group::new();
    let mut add = |c: char| {
        if c == ' ' || !py_space(c) && (c.is_ascii() || fold(c).is_none()) {
            strings.insert(c.to_ascii_lowercase().to_string().into_bytes());
        }
        strings.len() <= CROSS_LIMIT
    };
    let small = match class {
        Class::Unicode(class) => class.iter().flat_map(|r| r.start()..=r.end()).all(&mut add),
        Class::Bytes(class) => class.iter().flat_map(|r| r.start()..=r.end()).all(|b| b.is_ascii() && add(b.into())),
    };
    small.then_some(strings)
}

/// The letter of ASCII that the character `c` outside ASCII matches where case is ignored, such as `s` for `ſ`.
fn fold(c: char) -> Option<char> {
    let folds = lazy!(Vec<(char, char)>, {
        let mut folds = Vec::new();
        for letter in 'a'..='z' {
            if let HirKind::Class(Class::Unicode(class)) = regex_syntax::parse(&format!("(?i){letter}")).unwrap().kind()
            {
                let others = class.iter().flat_map(|r| r.start()..=r.end()).filter(|c| !c.is_ascii());
                folds.extend(others.map(|c| (c, letter)));
            }
        }
        folds
    });
    folds.iter().find(|f| f.0 == c).map(|f| f.1)
}

/// A paragraph that rules are matched against, as its text and the line where each part of the text starts.
///
/// The text differs from its lines in these ways:
///
/// - A run of whitespace is one space, so a space in a pattern matches a line break.
/// - A character outside ASCII that matches a letter of ASCII where case is ignored, such as `ſ`, is that letter.
/// - A span of code is the word `X`.
///
/// The groups of a rule leave out whitespace other than a space and the characters that fold to ASCII, since the
/// text has neither.
pub struct Paragraph {
    text: String,
    /// The offset in `text` where each line starts, with the number of the line.
    starts: Vec<(usize, usize)>,
}

impl Paragraph {
    /// The paragraph of `lines`, which pair a line number with its text, without the marker of a list item.
    ///
    /// Where `quotes`, each quotation in double quotes stands as the word `X` too.
    pub fn new(lines: &[(usize, &str)], quotes: bool) -> Paragraph {
        let marker = lines.first().and_then(|line| list_item(line.1)).unwrap_or(0);
        let mut joined = lines.iter().map(|line| line.1).collect::<Vec<_>>().join("\n");
        if memchr::memchr(BREAK as u8, joined.as_bytes()).is_some() {
            joined = joined.replace(BREAK, "");
        }
        let joined = without_code(&joined[marker..]);
        let joined = if quotes { replace(regex!(r#""[^"]*""#), &joined, "X") } else { Cow::Borrowed(&joined[..]) };
        let mut text = String::with_capacity(joined.len());
        let mut starts = vec![(0, lines.first().map_or(0, |line| line.0))];
        let (mut line, mut space, mut broken) = (0, false, false);
        for c in joined.chars() {
            if c == '\n' || c == BREAK {
                line = (line + 1).min(lines.len() - 1);
                broken = true;
            }
            if py_space(c) || c == BREAK {
                space |= c != BREAK;
                continue;
            }
            if space && !text.is_empty() {
                text.push(' ');
            }
            if broken {
                starts.push((text.len(), lines[line].0));
            }
            (space, broken) = (false, false);
            text.push(if c.is_ascii() { c } else { fold(c).unwrap_or(c) });
        }
        Paragraph { text, starts }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The number of the line where the offset `at` of the text is.
    fn line(&self, at: usize) -> usize {
        self.starts[self.starts.partition_point(|&(start, _)| start <= at) - 1].1
    }
}

/// The paragraphs of `lines`, which pair a line number with its text, without code, tables and fenced blocks.
///
/// A list item is a paragraph of its own, and the text of a line is trimmed of whitespace at either end.
pub fn paragraphs<'a>(lines: impl IntoIterator<Item = (usize, &'a str)>) -> Vec<Vec<(usize, &'a str)>> {
    let (mut paragraphs, mut current, mut fenced) = (Vec::new(), Vec::<(usize, &str)>::new(), false);
    for (k, line) in lines {
        let stripped = line.trim_matches(py_space);
        if stripped.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let in_item = current.first().is_some_and(|&(_, first)| list_item(first).is_some());
        let code = fenced || line.starts_with("    ") && !in_item || stripped.starts_with('|');
        if stripped.is_empty() || code || list_item(line).is_some() && !current.is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
            if stripped.is_empty() || code {
                continue;
            }
        }
        current.push((k, stripped));
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    paragraphs
}

/// The end of the marker of a list item that starts `line`.
pub fn list_item(line: &str) -> Option<usize> {
    regex!(r"^\s*(?:[-*]|\d+\.)\s+").find(line).map(|m| m.end())
}

/// `s` without the code and links that would match a rule as prose.
///
/// - A span of code is the word `X`.
/// - A link is its text without its target.
/// - An abbreviation such as `e.g.` is `eg`, so that its full stops do not end a sentence.
pub fn without_code(s: &str) -> String {
    let s = replace(regex!(r"`[^`]*`"), s, "X");
    let s = replace(regex!(r"\]\([^)]*\)"), &s, "]");
    regex!(r"(?i)\b(?:e\.g|i\.e|etc|vs|cf)\.").replace_all(&s, "eg").into_owned()
}

/// `text` with each match of `pattern` replaced by `with`, then by as many [`BREAK`]s as the match has line breaks.
///
/// A replaced span that crosses lines keeps its line breaks, so each line after it keeps its number.
fn replace<'a>(pattern: &Regex, text: &'a str, with: &str) -> Cow<'a, str> {
    pattern.replace_all(text, |m: &Captures| {
        let breaks = memchr::memchr_iter(b'\n', m[0].as_bytes()).count();
        with.chars().chain(std::iter::repeat_n(BREAK, breaks)).collect::<String>()
    })
}
