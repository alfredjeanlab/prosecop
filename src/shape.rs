//! The check of the docs of one language against the named rules that a ruleset's `rust.txt` or `python.txt` turns on.
//!
//! A rule here checks the shape of a doc or where a doc may be, which a pattern of `docs.txt` cannot see. A rule may
//! also check the names of the code, where it needs the code's syntax, as [`crate::possessor`] and
//! [`crate::error_words`] do. Each rule is named for its language, so a rules file of one language rejects the name of a
//! rule of another.

use crate::clauses;
use crate::docs::{FileReport, blocks, sections, sentences};
use crate::error_words;
use crate::lex::Lang;
use crate::patterns::{Found, Paragraph, list_item, paragraphs, without_code};
use crate::possessor;
use crate::python::docstrings;
use crate::rules::{Kind, Ruleset};
use crate::{Output, py_space};

/// The most words of the first paragraph of the doc of an item.
const SUMMARY_WORDS: usize = 25;

/// The most sentences of the first paragraph of a doc.
const SUMMARY_SENTENCES: usize = 2;

/// The most words of each sentence in a pair that `rust_short_paragraph` and `python_short_paragraph` join.
const SHORT_SENTENCE_WORDS: usize = 8;

/// A rule that a rules file may turn on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rule {
    RustSummarySentence,
    RustSummaryWords,
    RustSummaryClauses,
    RustShortParagraph,
    RustNoTestModuleDocs,
    RustNoTestDocs,
    RustStructDoc,
    RustEnumDoc,
    RustTraitDoc,
    RustFnDoc,
    RustPossessiveOf,
    RustErrorWords,
    PythonSummarySentence,
    PythonSummaryWords,
    PythonSummaryClauses,
    PythonShortParagraph,
    PythonNoTestModuleDocs,
    PythonNoTestDocs,
}

impl Rule {
    const ALL: [Rule; 18] = [
        Rule::RustSummarySentence,
        Rule::RustSummaryWords,
        Rule::RustSummaryClauses,
        Rule::RustShortParagraph,
        Rule::RustNoTestModuleDocs,
        Rule::RustNoTestDocs,
        Rule::RustStructDoc,
        Rule::RustEnumDoc,
        Rule::RustTraitDoc,
        Rule::RustFnDoc,
        Rule::RustPossessiveOf,
        Rule::RustErrorWords,
        Rule::PythonSummarySentence,
        Rule::PythonSummaryWords,
        Rule::PythonSummaryClauses,
        Rule::PythonShortParagraph,
        Rule::PythonNoTestModuleDocs,
        Rule::PythonNoTestDocs,
    ];

    /// Returns the name used to enable the rule in a rules file.
    fn name(self) -> &'static str {
        match self {
            Rule::RustSummarySentence => "rust_summary_sentence",
            Rule::RustSummaryWords => "rust_summary_words",
            Rule::RustSummaryClauses => "rust_summary_clauses",
            Rule::RustShortParagraph => "rust_short_paragraph",
            Rule::RustNoTestModuleDocs => "rust_no_test_module_docs",
            Rule::RustNoTestDocs => "rust_no_test_docs",
            Rule::RustStructDoc => "rust_struct_doc",
            Rule::RustEnumDoc => "rust_enum_doc",
            Rule::RustTraitDoc => "rust_trait_doc",
            Rule::RustFnDoc => "rust_fn_doc",
            Rule::RustPossessiveOf => "rust_possessive_of",
            Rule::RustErrorWords => "rust_error_words",
            Rule::PythonSummarySentence => "python_summary_sentence",
            Rule::PythonSummaryWords => "python_summary_words",
            Rule::PythonSummaryClauses => "python_summary_clauses",
            Rule::PythonShortParagraph => "python_short_paragraph",
            Rule::PythonNoTestModuleDocs => "python_no_test_module_docs",
            Rule::PythonNoTestDocs => "python_no_test_docs",
        }
    }

    fn lang(self) -> Lang {
        match self {
            Rule::PythonSummarySentence
            | Rule::PythonSummaryWords
            | Rule::PythonSummaryClauses
            | Rule::PythonShortParagraph
            | Rule::PythonNoTestModuleDocs
            | Rule::PythonNoTestDocs => Lang::Python,
            _ => Lang::Rust,
        }
    }
}

impl Kind {
    /// Returns the language whose docs the check of this kind reads.
    fn lang(self) -> Lang {
        if self == Kind::Rust { Lang::Rust } else { Lang::Python }
    }
}

/// Whether the Rust check reads the files of `lang`.
pub fn reads_rust(lang: Lang) -> bool {
    lang == Lang::Rust
}

/// Whether the Python check reads the files of `lang`.
pub fn reads_python(lang: Lang) -> bool {
    lang == Lang::Python
}

/// Parses the rules that `text` turns on as the rules file `file` of `lang`.
///
/// Each line is the name of a rule, a comment that starts with `#`, or empty.
fn parse(text: &str, lang: Lang, file: &str) -> Result<Vec<Rule>, String> {
    let mut rules = Vec::new();
    for (n, line) in (1..).zip(text.lines()) {
        let name = line.split('#').next().unwrap_or_default().trim();
        if name.is_empty() {
            continue;
        }
        let Some(rule) = Rule::ALL.into_iter().find(|r| r.lang() == lang && r.name() == name) else {
            let names: Vec<&str> = Rule::ALL.into_iter().filter(|r| r.lang() == lang).map(Rule::name).collect();
            return Err(format!(
                "{file}:{n}: {name} is not a rule of this file, whose rules are:\n  {}",
                names.join("\n  ")
            ));
        };
        rules.push(rule);
    }
    Ok(rules)
}

/// The check of the docs of one language against the rules that are on.
pub struct Check {
    lang: Lang,
    rules: Vec<Rule>,
    name: String,
    advice: String,
}

impl Check {
    /// Builds a check for `kind` from the rules that the file of that kind in `ruleset` turns on.
    pub fn new(ruleset: &Ruleset, kind: Kind) -> Result<Check, String> {
        let lang = kind.lang();
        let file = format!("{}/{}", ruleset.name, kind.file());
        let rules = parse(ruleset.rules(kind).unwrap_or_default(), lang, &file)?;
        Ok(Check { lang, rules, name: ruleset.name.clone(), advice: ruleset.advice(kind).to_string() })
    }

    /// Whether the check reads a file of `lang`.
    pub fn reads(&self, lang: Lang) -> bool {
        self.lang == lang
    }

    fn on(&self, rule: Rule) -> bool {
        self.rules.contains(&rule)
    }

    /// Checks the docs of `text` at `path` against the rules that are on.
    pub fn file(&self, path: &str, text: &str) -> FileReport {
        let found = match self.lang {
            Lang::Rust => self.check_rust(path, text),
            _ => self.check_python(path, text),
        };
        FileReport::new(path, found)
    }

    /// Joins the reports of every file, and prints the ruleset's advice on stderr where they break a rule.
    ///
    /// The message of each broken rule tells how to fix it, so the advice is general.
    pub fn finish<'a>(&self, reports: impl Iterator<Item = &'a FileReport>) -> Output {
        let mut out = Output::default();
        FileReport::join(reports, &mut out);
        if !out.stdout.is_empty() && !self.advice.is_empty() {
            out.stderr += &format!("Docs of {} found:\n\n{}", self.name, self.advice);
        }
        out
    }

    fn check_rust(&self, path: &str, text: &str) -> Vec<Found> {
        let test_module = format!("/{path}").contains("/tests/") || path.ends_with("tests.rs");
        let source_lines: Vec<&str> = text.split('\n').collect();
        let mut found = Vec::new();
        for (kind, start, block) in blocks(text) {
            let item = (kind == '/').then(|| item(&source_lines[start + block.len()..])).flatten();
            let test = item.as_ref().is_some_and(|item| item.test && item.kind == "fn");
            if kind == '!' && test_module && self.on(Rule::RustNoTestModuleDocs) {
                let message = "a test module may not have a module doc".into();
                found.push((start + 1, Rule::RustNoTestModuleDocs.name(), message, true));
            } else if test && self.on(Rule::RustNoTestDocs) {
                let message = "a #[test] function may not have a doc comment".into();
                found.push((start + 1, Rule::RustNoTestDocs.name(), message, true));
            } else {
                if let Some(item) = &item {
                    self.opening(item, &block, start + 1, &mut found);
                }
                let lines: Vec<(usize, &str)> = (start + 1..).zip(block).collect();
                let rules = (Rule::RustSummarySentence, Rule::RustSummaryWords, Rule::RustSummaryClauses);
                self.summary(rules, kind == '!', &lines, &mut found);
                self.short_paragraphs(Rule::RustShortParagraph, &lines, &mut found);
            }
        }
        if self.on(Rule::RustPossessiveOf) {
            found.extend(possessor::check(text, Rule::RustPossessiveOf.name()));
        }
        if self.on(Rule::RustErrorWords) {
            found.extend(error_words::check(text, Rule::RustErrorWords.name()));
        }
        found
    }

    fn check_python(&self, path: &str, source: &str) -> Vec<Found> {
        let test_module = regex!(r"(^|/)(tests?/|test_[^/]*\.py$|tests\.py$)").is_match(path);
        let source_lines: Vec<&str> = source.split('\n').collect();
        let mut found = Vec::new();
        for doc in docstrings(source, &source_lines) {
            if doc.kind == '!' && test_module && self.on(Rule::PythonNoTestModuleDocs) {
                let message = "a test module may not have a module docstring".into();
                found.push((doc.start + 1, Rule::PythonNoTestModuleDocs.name(), message, true));
                continue;
            }
            if regex!(r"^test(?:_|$)").is_match(&doc.function) && self.on(Rule::PythonNoTestDocs) {
                let message = "a test function may not have a docstring".into();
                found.push((doc.start + 1, Rule::PythonNoTestDocs.name(), message, true));
                continue;
            }
            let prose = sections(&doc.text);
            let lines: Vec<(usize, &str)> = prose.iter().map(|(k, line)| (doc.start + k + 1, line.as_str())).collect();
            let rules = (Rule::PythonSummarySentence, Rule::PythonSummaryWords, Rule::PythonSummaryClauses);
            self.summary(rules, doc.kind == '!', &lines, &mut found);
            self.short_paragraphs(Rule::PythonShortParagraph, &lines, &mut found);
        }
        found
    }

    /// Adds to `found` the broken rule of the opening of the doc of `item` that starts on `line`.
    ///
    /// - The doc of a struct, an enum or a trait describes a value or a type, so it may not start with a question
    ///   word such as "What" or "Whether".
    /// - The doc of a function describes what the function does. Its first clause therefore may not be a noun phrase of
    ///   "A", "An" or "The" whose head noun takes an "of", such as "The name of the file".
    /// - A filler verb before that noun phrase, as in "Finds the name of the file", is rejected too, but "Finds a
    ///   name of the file" is allowed.
    /// - A verb of [`BARE_VERBS`] may not start the doc of a function unless a word of its name starts with the
    ///   verb's stem, as in `ask_user`.
    fn opening(&self, item: &Item, block: &[&str], line: usize, found: &mut Vec<Found>) {
        let Some(first) = block.iter().find_map(|l| l.split(py_space).find(|w| !w.is_empty())) else { return };
        let word = first.trim_end_matches(|c: char| !c.is_alphanumeric());
        let (rule, what) = match item.kind {
            "struct" | "union" => (Rule::RustStructDoc, "struct"),
            "enum" => (Rule::RustEnumDoc, "enum"),
            "trait" => (Rule::RustTraitDoc, "trait"),
            _ => (Rule::RustFnDoc, "function"),
        };
        if !self.on(rule) {
            return;
        }
        let opening = match rule {
            Rule::RustFnDoc => {
                let paragraph: Vec<&str> = block.iter().copied().take_while(|l| !l.trim().is_empty()).collect();
                let text = without_code(&paragraph.join(" "));
                let clause = text.split([',', '.']).next().unwrap_or_default().trim_start();
                let noun = regex!(r"^(A|An|The)\s+(?:\S+\s+){0,3}of\b").captures(clause);
                let filler = regex!(
                    r"^(Finds|Returns|Gets|Gives|Takes|Looks up|Computes|Evaluates|Builds|Locates|Makes|Names|Reports)\s+the\s+(?:\S+\s+){0,3}of\b"
                )
                .captures(clause);
                match (noun, filler) {
                    (Some(noun), _) => format!("{} … of …", &noun[1]),
                    (_, Some(filler)) => format!("{} the … of …", &filler[1]),
                    _ if BARE_VERBS.iter().any(|(verb, stem)| {
                        *verb == word && !name_words(item.name).iter().any(|w| w.starts_with(stem))
                    }) =>
                    {
                        word.to_string()
                    }
                    _ => return,
                }
            }
            _ if ["What", "How", "Whether", "Where"].contains(&word) => word.to_string(),
            _ => return,
        };
        let suggestion = match rule {
            Rule::RustFnDoc if item.returns_bool => "start with \"Whether …\" because it returns a bool".to_string(),
            Rule::RustFnDoc => "start with a verb explaining what the function does, also considering anything not \
                                obvious from its signature. Do not use a filler verb before the same noun phrase"
                .to_string(),
            Rule::RustTraitDoc => {
                let name = name_words(item.name).join(" ");
                format!(
                    "start with \"Types that …\" or \"A type that …\", with something more specific such as \"Views \
                     that …\" or \"A view that …\", or with \"{} {name} is …\" or \"{} {name} represents …\"",
                    article(&name),
                    article(&name),
                )
            }
            _ if item.name.contains("Error") => "start with \"Error returned …\"".to_string(),
            _ => "start with \"The\" or \"A/An\" and a noun phrase that describes its value, not one that only \
                  repeats its name"
                .to_string(),
        };
        let message = format!(
            "the doc of {} {what} may not start with \"{opening}\", so {suggestion}",
            article(what).to_lowercase()
        );
        found.push((line, rule.name(), message, true));
    }

    /// Adds to `found` each broken rule of the summary of the doc in `lines`.
    ///
    /// - The first of `rules` rejects a first paragraph of too many sentences, unless it is a list item.
    /// - The second rejects a first paragraph of more than [`SUMMARY_WORDS`] words, unless the doc is of a module.
    /// - The third rejects a first paragraph that tacks clauses onto its sentences after commas.
    fn summary(&self, rules: (Rule, Rule, Rule), module: bool, lines: &[(usize, &str)], found: &mut Vec<Found>) {
        let (sentence, words, clauses) = (self.on(rules.0), self.on(rules.1) && !module, self.on(rules.2));
        if !sentence && !words && !clauses {
            return;
        }
        let Some(lines) = paragraphs(lines.iter().copied()).into_iter().next() else { return };
        let first = lines[0].0;
        let paragraph = Paragraph::new(&lines, false);
        let count = sentences(paragraph.text()).len();
        if sentence && count > SUMMARY_SENTENCES && list_item(lines[0].1).is_none() {
            let message = format!("the first paragraph must be at most {SUMMARY_SENTENCES} sentences, not {count}");
            found.push((first, rules.0.name(), message, true));
        }
        let count = paragraph.text().split(py_space).filter(|w| !w.is_empty()).count();
        if words && count > SUMMARY_WORDS {
            let message = format!("the first paragraph must be at most {SUMMARY_WORDS} words, not {count}");
            found.push((first, rules.1.name(), message, true));
        }
        if let Some(message) = clauses.then(|| clauses::tacked(Paragraph::new(&lines, true).text())).flatten() {
            let message = format!("{message}, so drop the clause rather than move it to another sentence or paragraph");
            found.push((first, rules.2.name(), message, true));
        }
    }

    /// Adds to `found` each paragraph of `lines` that is one short sentence after another such paragraph.
    ///
    /// A sentence is short where it has at most [`SHORT_SENTENCE_WORDS`] words.
    /// The rule skips a pair of paragraphs in these cases:
    ///
    /// - Either one is a heading or a list item.
    /// - Either one ends in a colon, which introduces what follows.
    /// - A block of code or more than one blank line is between them.
    fn short_paragraphs(&self, rule: Rule, lines: &[(usize, &str)], found: &mut Vec<Found>) {
        if !self.on(rule) {
            return;
        }
        let groups = paragraphs(lines.iter().copied());
        for pair in groups.windows(2) {
            let (before, after) = (&pair[0], &pair[1]);
            let prose = |group: &[(usize, &str)]| {
                !group[0].1.starts_with('#')
                    && list_item(group[0].1).is_none()
                    && !group[group.len() - 1].1.ends_with(':')
            };
            let (last, first) = (before[before.len() - 1], after[0]);
            if !prose(before) || !prose(after) || first.0 != last.0 + 2 {
                continue;
            }
            let (before, after) = (Paragraph::new(before, false), Paragraph::new(after, false));
            let short = |paragraph: &Paragraph| {
                sentences(paragraph.text()).len() == 1 && word_count(paragraph.text()) <= SHORT_SENTENCE_WORDS
            };
            if short(&before) && short(&after) {
                let message = "put this sentence in the paragraph before it, as its second sentence".into();
                found.push((first.0, rule.name(), message, true));
            }
        }
    }
}

/// Splits `text` on spaces and counts its words.
fn word_count(text: &str) -> usize {
    text.split(py_space).filter(|w| !w.is_empty()).count()
}

/// The verbs that are filler before any object in the doc of a function and the stems that allow them.
///
/// A verb is allowed where a word of the function's name starts with its stem.
const BARE_VERBS: &[(&str, &str)] =
    &[("Gives", "give"), ("Takes", "take"), ("Tells", "tell"), ("Says", "say"), ("Answers", "answer"), ("Asks", "ask")];

/// The item that a doc comment documents.
struct Item<'a> {
    /// The keyword of the item, such as `fn`, `struct`, `enum`, `union` or `trait`.
    kind: &'a str,
    name: &'a str,
    /// Whether one of the attributes of the item is `#[test]`, or a `test` of a crate such as `#[tokio::test]`.
    test: bool,
    /// Whether the item is a function whose signature returns `bool`.
    returns_bool: bool,
}

/// The function, struct, enum, union or trait that `lines` start with after its attributes, if it is one of them.
fn item<'a>(lines: &[&'a str]) -> Option<Item<'a>> {
    let (mut test, mut depth) = (false, 0i64);
    for (k, line) in lines.iter().enumerate() {
        let line = line.trim_matches(py_space);
        if depth == 0 && !line.starts_with("#[") && !line.is_empty() && !line.starts_with("//") {
            let header = regex!(
                r#"^(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:auto\s+)?(?:extern\s+"[^"]*"\s+)?(fn|struct|enum|union|trait)\s+([A-Za-z_][A-Za-z0-9_]*)"#
            )
            .captures(line)?;
            let kind = header.get(1)?.as_str();
            // The signature of a function may wrap, and it ends at the brace of its body or at its semicolon.
            let mut signature = String::new();
            for line in lines[k..].iter().take(20) {
                signature.push_str(line.split('{').next().unwrap_or_default());
                signature.push(' ');
                if line.contains('{') || line.trim_end().ends_with(';') {
                    break;
                }
            }
            let returns_bool = kind == "fn" && regex!(r"->\s*bool\b\s*(?:where\b|;|$)").is_match(signature.trim_end());
            return Some(Item { kind, name: header.get(2)?.as_str(), test, returns_bool });
        }
        if line.starts_with("#[") || depth != 0 {
            test |= regex!(r"#\[(?:[\w:]+::)?test\]").is_match(line);
            depth += line.matches('[').count() as i64 - line.matches(']').count() as i64;
        }
    }
    None
}

/// Splits `name` into words at underscores and changes of case, such as `HTTPServer` into `HTTP` and `server`.
///
/// Only an acronym, a word of two or more capitals, keeps its case.
fn name_words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words: Vec<String> = Vec::new();
    for (k, &c) in chars.iter().enumerate() {
        if c == '_' {
            continue;
        }
        let previous = k.checked_sub(1).map(|k| chars[k]);
        let next_lower = chars.get(k + 1).is_some_and(|c| c.is_lowercase());
        let starts = match previous {
            None | Some('_') => true,
            Some(p) => c.is_uppercase() && (!p.is_uppercase() || next_lower),
        };
        match words.last_mut() {
            Some(word) if !starts => word.push(c),
            _ => words.push(c.to_string()),
        }
    }
    for word in &mut words {
        if word.chars().count() == 1 || word.chars().any(char::is_lowercase) {
            *word = word.to_lowercase();
        }
    }
    words
}

/// Picks "A" or "An" for `phrase` by the sound of its first word, reading an acronym such as `SQL` letter by letter.
fn article(phrase: &str) -> &'static str {
    let word = phrase.split(' ').next().unwrap_or_default();
    let acronym = word.len() > 1 && word.chars().all(|c| !c.is_lowercase());
    let vowels = if acronym { "AEFHILMNORSX" } else { "aeiouAEIOU" };
    if word.starts_with(|c| vowels.contains(c)) { "An" } else { "A" }
}
