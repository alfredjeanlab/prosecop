//! The check that an identifier or a file name does not have a forbidden word of a [`Ruleset`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::context::{Context, Contexts};
use crate::lex::{self, Lang, Token};
use crate::rules::{Kind, Ruleset};
use crate::walk::{Allow, Globs, Options};
use crate::{Lines, Output};

/// The places where a forbidden word is allowed, and the reason why it is forbidden elsewhere.
#[derive(Default)]
struct Scope {
    paths: Vec<String>,
    globs: Vec<Globs>,
    compounds: Vec<Vec<String>>,
    /// The entries of `--allow` that have a context or a glob.
    entries: Vec<Allow>,
    contexts: Vec<Context>,
    /// The only contexts where the word is forbidden, or empty where it is forbidden in all of them.
    only: Vec<Context>,
    exact: bool,
    reason: String,
}

impl Scope {
    /// Whether the word at `index` of the identifier split into `parts` is allowed in `context` of the file at `path`.
    ///
    /// The `parts` of a file name include the words of its extension, so `stem_len` is the count of the words before it.
    /// A file name has no context.
    fn allows(&self, path: &str, parts: &[String], index: usize, stem_len: usize, context: Option<Context>) -> bool {
        let within = |compound: &Vec<String>| {
            let first = index.saturating_sub(compound.len() - 1);
            (first..=index).any(|start| parts.get(start..start + compound.len()) == Some(compound))
        };
        self.exact && stem_len != 1
            || !self.only.is_empty() && !context.is_some_and(|c| self.only.contains(&c))
            || context.is_some_and(|c| self.contexts.contains(&c))
            || self.paths.iter().any(|p| path.starts_with(p.as_str()))
            || self.globs.iter().any(|g| g.matches(path))
            || self.compounds.iter().any(within)
            || self.entries.iter().any(|entry| within(&entry.compound) && entry.applies(path, context))
    }
}

/// The forbidden words and a lookup by length and first letter that does not allocate.
struct Forbidden {
    scopes: HashMap<String, Scope>,
    buckets: Vec<Vec<String>>,
}

impl Forbidden {
    /// Parses the word list `text` of `file` and adds the words of `--forbid` and `--allow`.
    ///
    /// - A word of `--forbid` adds nothing where the list already forbids it.
    /// - A word of `--allow` is no longer forbidden, and a compound of `--allow` is allowed for each word that it has.
    /// - An entry of `--allow` with a context or a glob is allowed only where [`Allow::applies`].
    fn parse(text: &str, file: &str, forbid: &[String], allow: &[Allow]) -> Result<Forbidden, String> {
        let mut scopes = HashMap::new();
        for (n, line) in text.lines().enumerate() {
            let (body, reason) = line.split_once('#').unwrap_or((line, ""));
            let mut tokens = body.split_whitespace();
            let Some(word) = tokens.next() else { continue };
            let (word, exact) = word.strip_prefix('=').map_or((word, false), |w| (w, true));
            let mut scope = Scope { exact, reason: reason.trim().to_string(), ..Scope::default() };
            let mut target = "";
            for token in tokens {
                match token {
                    "except" | "allow" | "only" => target = token,
                    glob if target == "except" && glob.contains('*') => {
                        let glob = Globs::new(Path::new("."), &[glob]);
                        scope.globs.push(glob.map_err(|e| format!("{file}:{}: {e}", n + 1))?)
                    }
                    path if target == "except" => scope.paths.push(path.to_string()),
                    compound if target == "allow" && compound.contains('_') => {
                        scope.compounds.push(compound.to_lowercase().split('_').map(String::from).collect())
                    }
                    context if !target.is_empty() => {
                        let contexts = if target == "only" { &mut scope.only } else { &mut scope.contexts };
                        contexts.push(Context::from_word(context).map_err(|e| format!("{file}:{}: {e}", n + 1))?)
                    }
                    _ => {}
                }
            }
            scopes.insert(word.to_string(), scope);
        }
        for word in forbid {
            let reason = "The word is forbidden by --forbid.".to_string();
            let (word, exact) = word.strip_prefix('=').map_or((word.as_str(), false), |w| (w, true));
            scopes.entry(word.to_lowercase()).or_insert(Scope { exact, reason, ..Scope::default() });
        }
        for entry in allow {
            let everywhere = entry.context.is_none() && entry.files.is_none();
            if let ([word], true) = (entry.compound.as_slice(), everywhere) {
                scopes.remove(word);
                continue;
            }
            for word in &entry.compound {
                let Some(scope) = scopes.get_mut(word) else { continue };
                if everywhere {
                    scope.compounds.push(entry.compound.clone());
                } else {
                    scope.entries.push(entry.clone());
                }
            }
        }
        let mut buckets = vec![Vec::new(); 26 * 26];
        for word in scopes.keys() {
            if let Some(bucket) = Self::bucket(word.as_bytes()) {
                buckets[bucket].push(word.clone());
            }
        }
        Ok(Forbidden { scopes, buckets })
    }

    /// Maps `word` to a bucket by its first two letters without case, or to `None` where either is not an ASCII letter.
    ///
    /// A word that has no bucket is never found, so a forbidden word must start with two ASCII letters.
    fn bucket(word: &[u8]) -> Option<usize> {
        let letter = |c: &u8| c.to_ascii_lowercase().checked_sub(b'a').filter(|&c| c < 26).map(usize::from);
        Some(letter(word.first()?)? * 26 + letter(word.get(1)?)?)
    }

    /// Whether `word` is forbidden without regard to case.
    fn has(&self, word: &[u8]) -> bool {
        Self::bucket(word).is_some_and(|b| self.buckets[b].iter().any(|w| w.as_bytes().eq_ignore_ascii_case(word)))
    }
}

/// Calls `f` with each word of an identifier or a file name, split as `[A-Z]+(?![a-z])|[A-Z]?[a-z]+` finds them.
fn words<'a>(name: &'a [u8], mut f: impl FnMut(&'a [u8]) -> bool) -> bool {
    let run = |mut q: usize, class: fn(&u8) -> bool| {
        while name.get(q).is_some_and(class) {
            q += 1;
        }
        q
    };
    let mut p = 0;
    while p < name.len() {
        let mut q = p + 1;
        if name[p].is_ascii_uppercase() {
            q = run(q, u8::is_ascii_uppercase);
            if name.get(q).is_some_and(u8::is_ascii_lowercase) {
                if q - p >= 2 && f(&name[p..q - 1]) {
                    return true;
                }
                (p, q) = (q - 1, run(q, u8::is_ascii_lowercase));
            }
        } else if name[p].is_ascii_lowercase() {
            q = run(q, u8::is_ascii_lowercase);
        } else {
            p = q;
            continue;
        }
        if f(&name[p..q]) {
            return true;
        }
        p = q;
    }
    false
}

/// An identifier that has a forbidden word, by its line, name, context and the macros whose invocations enclose it.
///
/// The macros are listed only after `fn` outside a test, since a macro that another file defines may make a test.
type Ident = (usize, String, Context, Option<Vec<String>>);

/// The identifiers with forbidden words and the test macros of one file.
///
/// A file that was not lexed, such as Markdown, has the default scan, so only the directories of its path are checked.
#[derive(Default)]
pub struct Scan {
    lexed: bool,
    idents: Vec<Ident>,
    macros: Vec<String>,
}

fn scan(path: &str, text: &str, forbidden: &Forbidden) -> Scan {
    let name = path.rsplit('/').next().unwrap_or(path);
    let shebang = text.starts_with("#!/usr/bin/env python");
    let lang = Lang::from_name(name).filter(|&lang| reads(lang));
    let Some(lang) = lang.or(shebang.then_some(Lang::Python)) else {
        return Scan::default();
    };
    let keyword = if lang == Lang::Python { "def" } else { "fn" };
    let mut idents = Vec::new();
    let (mut after_test, mut previous) = (false, false);
    let mut contexts = Contexts::new(text, lang);
    lex::tokens(text, lang, |token| {
        let context = contexts.next(&token);
        match token {
            Token::Test => after_test = true,
            Token::Str(..) | Token::CfgTest | Token::Punct(..) => {}
            Token::Ident(start, end) => {
                let ident = &text[start..end];
                let exempt = previous && if lang == Lang::Python { ident.starts_with("test") } else { after_test };
                if let Some(context) = context.filter(|_| !exempt && words(ident.as_bytes(), |w| forbidden.has(w))) {
                    idents.push((start, ident, context, previous && lang != Lang::Python));
                }
                after_test &= !exempt;
                previous = ident == keyword;
            }
        }
    });
    let mut lines = Lines::new(text);
    let idents = idents
        .into_iter()
        .map(|(offset, name, context, after_fn)| {
            (lines.at(offset), name.to_string(), context, after_fn.then(|| invocations(text, offset)))
        })
        .collect();
    let macros = if lang == Lang::Rust { test_macros(text) } else { Vec::new() };
    Scan { lexed: true, idents, macros }
}

/// Lists the `macro_rules!` macros of `text` whose bodies have a `#[test]`.
fn test_macros(text: &str) -> Vec<String> {
    if memchr::memmem::find(text.as_bytes(), b"macro_rules!").is_none() {
        return Vec::new();
    }
    let b = text.as_bytes();
    regex!(r"macro_rules!\s+(\w+)\s*\{")
        .captures_iter(text)
        .filter_map(|caps| {
            let body = caps.get(0)?.end();
            let end = lex::closing(b, body - 1, b"{", b"}");
            memchr::memmem::find(&b[body..end], b"#[test]").map(|_| caps[1].to_string())
        })
        .collect()
}

/// Lists the names of the macros whose invocations in braces, such as `cases! { … }`, enclose `offset` of `text`.
fn invocations(text: &str, offset: usize) -> Vec<String> {
    let b = text.as_bytes();
    let mut names = Vec::new();
    for bang in memchr::memchr_iter(b'!', &b[..offset]) {
        let start = text[..bang]
            .char_indices()
            .rev()
            .take_while(|&(i, _)| lex::word_end(text, i) == bang)
            .last()
            .map_or(bang, |(i, _)| i);
        let brace = bang + 1 + text[bang + 1..].len() - text[bang + 1..].trim_start_matches(crate::py_space).len();
        if start < bang && b.get(brace) == Some(&b'{') {
            let end = lex::closing(b, brace, b"{", b"}");
            if brace < offset && offset < end {
                names.push(text[start..bang].to_string());
            }
        }
    }
    names
}

/// Formats `heading`, then a line for each of `keys` with the reason that `reason` gives for the key.
fn reasons<'a>(heading: &str, keys: &BTreeSet<String>, reason: impl Fn(&str) -> &'a str) -> String {
    keys.iter().fold(format!("{heading}\n"), |out, key| out + &format!("  {key}: {}\n", reason(key)))
}

/// Whether the identifiers of a file of `lang` are checked.
pub fn reads(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Python | Lang::Script | Lang::C)
}

/// The check of identifiers and file names against the word list of a ruleset.
pub struct Check {
    name: String,
    advice: String,
    forbidden: Forbidden,
}

impl Check {
    /// Builds the check from the word list of `ruleset` and the words of `--forbid` and `--allow` in `options`.
    pub fn new(ruleset: &Ruleset, options: &Options) -> Result<Check, String> {
        let list = ruleset.identifiers.as_deref().unwrap_or_default();
        let forbidden = Forbidden::parse(list, "identifiers.txt", &options.forbid, &options.allow)?;
        Ok(Check { name: ruleset.name.clone(), advice: ruleset.advice(Kind::Identifiers).to_string(), forbidden })
    }

    /// Whether `name` is of a language that the lexer reads or of a script without a suffix.
    pub fn opens(name: &str) -> bool {
        Lang::from_name(name).map_or(!name.contains('.'), reads)
    }

    /// Scans the `text` of the file at `path` if [`Check::opens`] did not skip it.
    pub fn file(&self, path: &str, text: Option<&str>) -> Scan {
        text.map_or_else(Scan::default, |text| scan(path, text, &self.forbidden))
    }

    /// Reports the forbidden words in the paths of `scans` and in the identifiers that they found, then the reason for
    /// each word and the advice.
    ///
    /// An identifier inside the invocation of a macro that makes tests is skipped, wherever in `scans` the macro is
    /// defined. The output fails where any word is found.
    pub fn finish(&self, scans: &[(&str, &Scan)]) -> Output {
        let forbidden = &self.forbidden;
        let macros: HashSet<&str> = scans.iter().flat_map(|(_, s)| &s.macros).map(String::as_str).collect();
        let mut out = Output::default();
        let mut found = BTreeSet::new();
        for &(path, scan) in scans {
            let mut parts: Vec<&str> = path.split('/').collect();
            if !scan.lexed {
                parts.pop();
            }
            let idents = scan.idents.iter().filter(|(_, _, _, invoked)| {
                !invoked.as_ref().is_some_and(|names| names.iter().any(|m| macros.contains(m.as_str())))
            });
            let names = parts.into_iter().map(|p| (1, p, None));
            let names = names.chain(idents.map(|(l, n, c, _)| (*l, n.as_str(), Some(*c))));
            for (line, name, context) in names {
                let mut lowered = Vec::new();
                words(name.as_bytes(), |w| {
                    lowered.push(String::from_utf8_lossy(w).to_lowercase());
                    false
                });
                let stem = name.split('.').next().unwrap_or(name);
                let mut stem_len = 0;
                words(stem.as_bytes(), |_| {
                    stem_len += 1;
                    false
                });
                for (index, word) in lowered.iter().enumerate() {
                    if let Some(scope) = forbidden.scopes.get(word)
                        && !scope.allows(path, &lowered, index, stem_len, context)
                    {
                        out.stdout += &format!("{path}:{line}: {word} in {name}\n");
                        found.insert(word.as_str().to_owned());
                    }
                }
            }
        }
        if !found.is_empty() {
            out.stderr += &reasons(&format!("Forbidden words of {} found:", self.name), &found, |word| {
                &self.forbidden.scopes[word].reason
            });
            out.stderr += &format!("\n{}", self.advice);
        }
        out.failed = !out.stdout.is_empty();
        out
    }
}
