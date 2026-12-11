//! `prosecop` checks the identifiers, strings and comments of a codebase against a ruleset.

/// The value of `$init`, computed once and shared by every thread.
macro_rules! lazy {
    ($ty:ty, $init:expr) => {{
        static VALUE: std::sync::LazyLock<$ty> = std::sync::LazyLock::new(|| $init);
        &*VALUE
    }};
}

/// The regular expression of the literal `$pattern`.
macro_rules! regex {
    ($pattern:literal) => {
        lazy!(regex::Regex, regex::Regex::new($pattern).unwrap())
    };
}

mod code;
mod context;
mod docs;
mod lex;
mod patterns;
mod python;
mod rules;
mod shape;
mod strings;
#[cfg(test)]
mod tests;
mod walk;

use std::io::Write;

use rules::Kind;
use std::process::ExitCode;

/// The text that a check prints to stdout and to stderr, and whether the command fails.
#[derive(Default)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub failed: bool,
}

/// Whether `c` is whitespace to Python's `str.isspace`, which adds the separators U+001C to U+001F to Unicode's.
pub fn py_space(c: char) -> bool {
    if c.is_ascii() { matches!(c, ' ' | '\t'..='\r' | '\x1c'..='\x1f') } else { c.is_whitespace() }
}

/// The line numbers of ascending offsets into a text.
pub struct Lines<'a> {
    text: &'a [u8],
    offset: usize,
    line: usize,
}

impl<'a> Lines<'a> {
    pub fn new(text: &'a str) -> Lines<'a> {
        Lines { text: text.as_bytes(), offset: 0, line: 1 }
    }

    /// Counts the line breaks before `offset` to give the number of its line, counting from 1.
    ///
    /// Each call counts only the line breaks after the offset of the call before, so `offset` may not be less.
    pub fn at(&mut self, offset: usize) -> usize {
        self.line += memchr::memchr_iter(b'\n', &self.text[self.offset..offset]).count();
        self.offset = offset;
        self.line
    }
}

/// The usage of the command line.
pub const USAGE: &str = "usage: prosecop RULESET [--ext .rs,.py,...] [--exclude GLOB,...] [--forbid WORD,...] \
[--allow WORD|COMPOUND,...] [PATH ...]
       prosecop -V|--version
RULESET is a built-in, such as claude@5, rust or python, a directory of rules files, or one file of either, such as \
claude@5/docs.txt or claude@5/docs";

/// Checks the files that `args` pick against the ruleset that the first of `args` names.
///
/// Each kind of text that the ruleset has rules for is checked, or only the kind of the rules file that it names.
pub fn run(root: &walk::Root, args: &[String]) -> Result<Output, String> {
    if let [flag] = args
        && (flag == "-V" || flag == "--version")
    {
        let stdout = format!("prosecop {}\n", env!("CARGO_PKG_VERSION"));
        return Ok(Output { stdout, ..Output::default() });
    }
    let first = args.first().filter(|a| !a.starts_with('-')).ok_or(USAGE)?;
    let (ruleset, picked) = rules::resolve(first)?;
    let options = walk::Options::parse(&args[1..])?;
    let words = !options.forbid.is_empty() || !options.allow.is_empty();
    let kinds: Vec<Kind> = match picked {
        Some(kind) if ruleset.rules(kind).is_none() => return Err(format!("{} has no {}", ruleset.name, kind.file())),
        Some(kind) => vec![kind],
        None => {
            Kind::ALL.into_iter().filter(|&k| ruleset.rules(k).is_some() || k == Kind::Identifiers && words).collect()
        }
    };
    if words && !kinds.contains(&Kind::Identifiers) {
        return Err("--forbid and --allow apply only to identifiers".into());
    }
    let reads = |kind| match kind {
        Kind::Identifiers => code::reads as fn(lex::Lang) -> bool,
        Kind::Docs => docs::reads,
        Kind::Strings => strings::reads,
        Kind::Rust => shape::reads_rust,
        Kind::Python => shape::reads_python,
    };
    for suffix in options.suffixes.iter().flatten() {
        if !kinds.iter().any(|&kind| walk::reads_suffix(suffix, reads(kind))) {
            return Err(format!("--ext {suffix}: {first} cannot read {suffix} files"));
        }
    }
    let kinds: Vec<(Kind, Option<Vec<String>>)> =
        kinds.into_iter().filter_map(|kind| Some((kind, options.reading(reads(kind))?.suffixes))).collect();
    check(&ruleset, &kinds, root, &options)
}

/// Checks the files that `options` pick for each of `kinds`, which pairs a kind with the suffixes that it reads.
///
/// Each file is walked and read once for every kind, and the reports follow the order of `kinds`.
pub fn check(
    ruleset: &rules::Ruleset,
    kinds: &[(Kind, Option<Vec<String>>)],
    root: &walk::Root,
    options: &walk::Options,
) -> Result<Output, String> {
    let suffixes = |kind| kinds.iter().find(|k| k.0 == kind).map(|k| &k.1);
    let identifiers =
        suffixes(Kind::Identifiers).map(|s| code::Check::new(ruleset, options).map(|c| (c, s))).transpose()?;
    let docs = suffixes(Kind::Docs).map(|s| docs::Check::new(ruleset).map(|c| (c, s))).transpose()?;
    let strings = suffixes(Kind::Strings).map(|s| strings::Check::new(ruleset).map(|c| (c, s))).transpose()?;
    let shape: Vec<(Kind, shape::Check, &Option<Vec<String>>)> = [Kind::Rust, Kind::Python]
        .into_iter()
        .filter_map(|kind| Some((kind, suffixes(kind)?)))
        .map(|(kind, s)| shape::Check::new(ruleset, kind).map(|c| (kind, c, s)))
        .collect::<Result<_, _>>()?;
    // The walk picks a file where any kind does, so it walks the suffixes of every kind.
    let mut walked = options.clone();
    walked.suffixes = match kinds.iter().any(|k| k.1.is_none()) {
        true => None,
        false => Some(kinds.iter().flat_map(|k| k.1.iter().flatten().cloned()).collect()),
    };
    let results = root.walk(&walked, |path, buffer| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let lang = lex::Lang::of_name(name);
        let picks = |s: &Option<Vec<String>>| s.as_ref().is_none_or(|s| s.iter().any(|s| walk::has_suffix(path, s)));
        let code = identifiers.as_ref().filter(|c| picks(c.1)).map(|c| (&c.0, code::Check::opens(name)));
        let docs = docs.as_ref().filter(|c| picks(c.1) && lang.is_some_and(docs::reads)).map(|c| &c.0);
        let strings = strings.as_ref().filter(|c| picks(c.1) && lang.is_some_and(strings::reads)).map(|c| &c.0);
        let shape: Vec<Option<&shape::Check>> =
            shape.iter().map(|c| (picks(c.2) && lang.is_some_and(|l| c.1.reads(l))).then_some(&c.1)).collect();
        let opened =
            code.is_some_and(|c| c.1) || docs.is_some() || strings.is_some() || shape.iter().any(Option::is_some);
        let text = opened.then(|| walk::read(&root.path, path, buffer)).flatten();
        let text = text.as_deref();
        (
            code.map(|(check, opens)| check.file(path, text.filter(|_| opens))),
            docs.map(|check| check.file(path, text.unwrap_or_default())),
            strings.map(|check| check.file(path, text.unwrap_or_default())),
            shape.into_iter().map(|check| check.map(|c| c.file(path, text.unwrap_or_default()))).collect::<Vec<_>>(),
        )
    })?;
    let mut out = Output::default();
    for (kind, _) in kinds {
        let found = match kind {
            Kind::Identifiers => {
                let scans: Vec<(&str, &code::Scan)> =
                    results.iter().filter_map(|(path, r)| Some((path.as_str(), r.0.as_ref()?))).collect();
                identifiers.as_ref().map(|c| c.0.finish(&scans))
            }
            Kind::Docs => docs.as_ref().map(|c| c.0.finish(results.iter().filter_map(|r| r.1.1.as_ref()))),
            Kind::Strings => strings.as_ref().map(|c| c.0.finish(results.iter().filter_map(|r| r.1.2.as_ref()))),
            Kind::Rust | Kind::Python => shape
                .iter()
                .position(|c| c.0 == *kind)
                .map(|k| shape[k].1.finish(results.iter().filter_map(|r| r.1.3[k].as_ref()))),
        };
        let found = found.unwrap_or_default();
        out.stdout += &found.stdout;
        out.stderr += &found.stderr;
        out.failed |= found.failed;
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = run(&walk::Root::default(), &args);
    let output = result.unwrap_or_else(|e| Output { stderr: e + "\n", failed: true, ..Output::default() });
    // A reader that stops early, such as `head`, has read all that it wanted.
    let _ = std::io::stdout().lock().write_all(output.stdout.as_bytes());
    let _ = std::io::stderr().lock().write_all(output.stderr.as_bytes());
    if output.failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}
