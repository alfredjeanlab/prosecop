//! `prosecop` checks the identifiers, strings and comments of a codebase against a ruleset.

/// The lazy value of `$init` that every thread shares.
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

mod clauses;
mod code;
mod commit;
mod context;
mod docs;
mod error_words;
mod lex;
mod license;
mod minified;
mod patterns;
mod possessor;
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

/// Whether `c` is whitespace to Python's `str.isspace`.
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
pub const USAGE: &str = "\
usage: prosecop RULESET[,RULESET...] [OPTIONS] [PATH...]

Rulesets:
  claude@5               check docs, identifiers and strings
  claude@5/docs          check only docs (or /identifiers, /strings)
  rust, python           check doc comments or docstrings
  ./rules                load your own rules from a directory

Options:
  --ext EXT,...          check only these file types
  --exclude GLOB,...     skip matching files and folders
  --forbid WORD,...      reject more words in identifiers
  --allow ENTRY,...      accept a word or compound in identifiers
  --commit FILE          check a commit message, or - for stdin
  --scope [NAME,...]     require type: or type(scope): in the subject of
                         --commit, with only the listed scopes if any
  -V, --version          print the version

Entries for --allow:
  given                  everywhere
  given@local            only in locals (or @field, @function, @type)
  given:src/             only in matching files and folders
  given@local:src/       only in locals in those files

Examples:
  prosecop claude@5,rust src/
  prosecop claude@5 --ext .rs,.py --exclude 'tests/*'
  prosecop claude@5 --allow given@local,given@field
  prosecop claude@5 --commit .git/COMMIT_EDITMSG --scope api,cli";

/// Checks the files that `args` pick against the rulesets that the first of `args` names.
///
/// Each kind of text that a ruleset has rules for is checked, or only the kind of the rules file that it names.
/// The words of `--forbid` join the first check of identifiers, and the words of `--allow` join every one.
/// With `--commit`, only a commit message is checked, and only against the rules for docs.
pub fn run(root: &walk::Root, args: &[String]) -> Result<Output, String> {
    if let [flag] = args
        && (flag == "-V" || flag == "--version")
    {
        let stdout = format!("prosecop {}\n", env!("CARGO_PKG_VERSION"));
        return Ok(Output { stdout, ..Output::default() });
    }
    let first = args.first().filter(|a| !a.starts_with('-')).ok_or(USAGE)?;
    let rulesets = rules::resolve_list(first)?;
    if let Some(message) = commit::Options::parse(&args[1..])? {
        return message.check(&root.path, &rulesets);
    }
    let options = walk::Options::parse(&args[1..])?;
    let words = !options.forbid.is_empty() || !options.allow.is_empty();
    let mut checks: Vec<(usize, Kind)> = Vec::new();
    for (index, (ruleset, picked)) in rulesets.iter().enumerate() {
        match picked {
            Some(kind) if ruleset.rules(*kind).is_none() => {
                return Err(format!("{} has no {}", ruleset.name, kind.file()));
            }
            Some(kind) => checks.push((index, *kind)),
            None => checks.extend(Kind::ALL.into_iter().filter(|&k| ruleset.rules(k).is_some()).map(|k| (index, k))),
        }
    }
    if words && !checks.iter().any(|c| c.1 == Kind::Identifiers) {
        // The words make a check of identifiers of their own, under the first ruleset that is not limited to a kind.
        let index = rulesets.iter().position(|r| r.1.is_none());
        let index = index.ok_or("--forbid and --allow apply only to identifiers")?;
        let at = checks.iter().position(|c| c.0 >= index).unwrap_or(checks.len());
        checks.insert(at, (index, Kind::Identifiers));
    }
    let reads = |kind| match kind {
        Kind::Identifiers => code::reads as fn(lex::Lang) -> bool,
        Kind::Docs => docs::reads,
        Kind::Strings => strings::reads,
        Kind::Rust => shape::reads_rust,
        Kind::Python => shape::reads_python,
    };
    for suffix in options.suffixes.iter().flatten() {
        if !checks.iter().any(|&(_, kind)| walk::reads_suffix(suffix, reads(kind))) {
            return Err(format!("--ext {suffix}: {first} cannot read {suffix} files"));
        }
    }
    let checks: Vec<(&rules::Ruleset, Kind, Option<Vec<String>>)> = checks
        .into_iter()
        .filter_map(|(index, kind)| Some((&rulesets[index].0, kind, options.reading(reads(kind))?.suffixes)))
        .collect();
    check(&checks, root, &options)
}

/// The check of one kind of text against the rules of one ruleset.
enum Checker {
    Identifiers(code::Check),
    Docs(docs::Check),
    Strings(strings::Check),
    Shape(shape::Check),
}

/// The report of one [`Checker`] for one file.
enum Report {
    Identifiers(code::Scan),
    /// The report of the check of docs or of the docs of one language.
    Docs(docs::FileReport),
    Strings(strings::FileReport),
}

/// Checks the files that `options` pick for each ruleset and kind of `checks`.
///
/// - Each file is walked and read once for every check, and the reports follow the order of `checks`.
/// - A license file is skipped by every check, even where `options` name its path.
/// - A minified file is skipped by every check in the same way.
/// - A license header is removed from the text of any other file before the checks.
/// - The words of `--forbid` in `options` join only the first check of identifiers, so that each is reported once.
pub fn check(
    checks: &[(&rules::Ruleset, Kind, Option<Vec<String>>)],
    root: &walk::Root,
    options: &walk::Options,
) -> Result<Output, String> {
    let mut forbid = Some(options);
    let without_forbid = walk::Options { forbid: Vec::new(), ..options.clone() };
    let checkers: Vec<(Checker, &Option<Vec<String>>)> = checks
        .iter()
        .map(|(ruleset, kind, suffixes)| {
            let checker = match kind {
                Kind::Identifiers => {
                    Checker::Identifiers(code::Check::new(ruleset, forbid.take().unwrap_or(&without_forbid))?)
                }
                Kind::Docs => Checker::Docs(docs::Check::new(ruleset)?),
                Kind::Strings => Checker::Strings(strings::Check::new(ruleset)?),
                Kind::Rust | Kind::Python => Checker::Shape(shape::Check::new(ruleset, *kind)?),
            };
            Ok((checker, suffixes))
        })
        .collect::<Result<_, String>>()?;
    // The walk picks a file where any check does, so it walks the suffixes of every check.
    let mut walked = options.clone();
    walked.suffixes = match checks.iter().any(|c| c.2.is_none()) {
        true => None,
        false => Some(checks.iter().flat_map(|c| c.2.iter().flatten().cloned()).collect()),
    };
    let results = root.walk(&walked, |path, buffer| {
        let name = path.rsplit('/').next().unwrap_or(path);
        if minified::is_name(name) {
            return checkers.iter().map(|_| None).collect();
        }
        let lang = lex::Lang::from_name(name);
        let picks = |s: &Option<Vec<String>>| s.as_ref().is_none_or(|s| s.iter().any(|s| walk::has_suffix(path, s)));
        let reads = |checker: &Checker| match checker {
            Checker::Identifiers(_) => true,
            Checker::Docs(_) => lang.is_some_and(docs::reads),
            Checker::Strings(_) => lang.is_some_and(strings::reads),
            Checker::Shape(c) => lang.is_some_and(|l| c.reads(l)),
        };
        let picked: Vec<Option<&Checker>> = checkers.iter().map(|(c, s)| (picks(s) && reads(c)).then_some(c)).collect();
        let licensed = license::is_name(name);
        let opens = |c: &&Checker| licensed || !matches!(c, Checker::Identifiers(_)) || code::Check::opens(name);
        let opened = picked.iter().flatten().any(opens);
        let text = opened.then(|| walk::read(&root.path, path, buffer)).flatten();
        if licensed && text.as_deref().is_some_and(license::is_text) {
            return picked.iter().map(|_| None).collect();
        }
        if let (Some(text), Some(lang)) = (text.as_deref(), lang)
            && minified::is_text(text, lang)
        {
            return picked.iter().map(|_| None).collect();
        }
        let text = text.map(|text| match lang {
            Some(lang) => license::without_header(text, lang),
            None => text,
        });
        let text = text.as_deref();
        let reports: Vec<Option<Report>> = picked
            .into_iter()
            .map(|checker| {
                Some(match checker? {
                    Checker::Identifiers(c) => {
                        Report::Identifiers(c.file(path, text.filter(|_| code::Check::opens(name))))
                    }
                    Checker::Docs(c) => Report::Docs(c.file(path, text.unwrap_or_default())),
                    Checker::Strings(c) => Report::Strings(c.file(path, text.unwrap_or_default())),
                    Checker::Shape(c) => Report::Docs(c.file(path, text.unwrap_or_default())),
                })
            })
            .collect();
        reports
    })?;
    let mut out = Output::default();
    for (index, (checker, _)) in checkers.iter().enumerate() {
        let reports = results.iter().filter_map(|(path, r)| Some((path.as_str(), r[index].as_ref()?)));
        let found = match checker {
            Checker::Identifiers(c) => {
                let scans: Vec<(&str, &code::Scan)> = reports
                    .filter_map(|(path, r)| match r {
                        Report::Identifiers(scan) => Some((path, scan)),
                        _ => None,
                    })
                    .collect();
                c.finish(&scans)
            }
            Checker::Docs(c) => c.finish(reports.filter_map(|r| match r.1 {
                Report::Docs(r) => Some(r),
                _ => None,
            })),
            Checker::Strings(c) => c.finish(reports.filter_map(|r| match r.1 {
                Report::Strings(r) => Some(r),
                _ => None,
            })),
            Checker::Shape(c) => c.finish(reports.filter_map(|r| match r.1 {
                Report::Docs(r) => Some(r),
                _ => None,
            })),
        };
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
