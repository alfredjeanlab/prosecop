//! The check of a commit message against the rules of prose, and of its subject against Conventional Commits.

use std::io::Read;
use std::path::Path;

use crate::docs::{self, FileReport};
use crate::patterns::Found;
use crate::rules::{Kind, Ruleset};
use crate::{Output, USAGE};

/// The types that a subject may start with.
const TYPES: &[&str] = &["feat", "fix", "perf", "refactor", "docs", "test", "chore", "build", "ci", "style", "revert"];

/// The names of the files where git keeps the message of a commit or a merge.
const FILES: &[&str] = &["COMMIT_EDITMSG", "MERGE_MSG"];

/// The options of a command line that checks a commit message.
pub struct Options {
    /// The file with the message, or `-` for stdin.
    file: String,
    /// The scopes that a subject may have, or `None` if the subject does not need a type.
    ///
    /// An empty list allows any scope.
    scopes: Option<Vec<String>>,
}

impl Options {
    /// Parses the arguments that follow the ruleset, or returns `None` where they do not check a commit message.
    ///
    /// The value of `--scope` is optional, and an argument after it is its value unless that argument starts with `--`.
    /// This is not ambiguous because `--commit` does not accept paths.
    pub fn parse(args: &[String]) -> Result<Option<Options>, String> {
        let has = |name: &str| args.iter().any(|a| a.split('=').next() == Some(name));
        if !has("--commit") {
            if has("--scope") {
                return Err("--scope applies only to --commit".into());
            }
            return match args.iter().find(|a| FILES.contains(&a.rsplit(['/', '\\']).next().unwrap_or(a))) {
                Some(path) => Err(format!("{path} is a commit message, which is checked with --commit {path}")),
                None => Ok(None),
            };
        }
        let (mut file, mut scopes) = (None, None);
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            let (flag, value) = arg.split_once('=').map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
            if !matches!(flag, "--commit" | "--scope") {
                return match flag.starts_with("--") && !USAGE.contains(&format!("  {flag} ")) {
                    true => Err(format!("unknown option {arg}\n{USAGE}")),
                    false => Err(format!("--commit cannot be used with {arg}")),
                };
            }
            let value = value.or_else(|| args.next_if(|a| !a.starts_with("--")).map(String::as_str));
            if flag == "--commit" {
                let value = value.filter(|v| !v.is_empty()).ok_or("--commit needs a file, or - for stdin")?;
                if file.replace(value.to_string()).is_some() {
                    return Err("--commit may be given only once".into());
                }
            } else {
                let names = value.unwrap_or_default().split(',').map(str::trim).filter(|v| !v.is_empty());
                let names: Vec<String> = names.map(String::from).collect();
                if value.is_some() && names.is_empty() {
                    return Err("--scope has an empty list of scopes".into());
                }
                scopes.get_or_insert_with(Vec::new).extend(names);
            }
        }
        let file = file.ok_or("--commit needs a file, or - for stdin")?;
        Ok(Some(Options { file, scopes }))
    }

    /// Reads the message and checks it against the docs rules of `rulesets`.
    ///
    /// A ruleset without docs rules is skipped, but it is an error where none of them has any.
    pub fn check(&self, root: &Path, rulesets: &[(Ruleset, Option<Kind>)]) -> Result<Output, String> {
        let mut checks = Vec::new();
        for (ruleset, picked) in rulesets {
            match picked {
                Some(kind) if *kind != Kind::Docs => {
                    return Err(format!("--commit checks only docs, not {}", kind.file()));
                }
                _ if ruleset.docs.is_some() => checks.push(docs::Check::new(ruleset)?),
                _ => {}
            }
        }
        if checks.is_empty() {
            let names: Vec<&str> = rulesets.iter().map(|r| r.0.name.as_str()).collect();
            return Err(format!("--commit: {} has no {}", names.join(","), Kind::Docs.file()));
        }
        let mut bytes = Vec::new();
        let (name, read) = match self.file.as_str() {
            "-" => ("<stdin>", std::io::stdin().lock().read_to_end(&mut bytes).map(|_| bytes)),
            file => (file, std::fs::read(root.join(file))),
        };
        let bytes = read.map_err(|e| format!("--commit {}: {e}", self.file))?;
        let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        let message = Message::new(&text);
        let mut out = Output::default();
        if let Some(scopes) = &self.scopes {
            let found = message.subject.and_then(|(line, subject)| check_subject(line, subject, scopes));
            FileReport::join([FileReport::new(name, found.into_iter().collect())].iter(), &mut out);
        }
        for check in &checks {
            let found = check.finish([check.prose(name, message.prose.iter().copied())].iter());
            out.stdout += &found.stdout;
            out.stderr += &found.stderr;
            out.failed |= found.failed;
        }
        Ok(out)
    }
}

/// The numbered lines of a commit message that are checked.
struct Message<'a> {
    /// The first line that is not empty or a comment.
    subject: Option<(usize, &'a str)>,
    /// The lines of prose. An empty line ends a paragraph.
    prose: Vec<(usize, &'a str)>,
}

impl<'a> Message<'a> {
    /// Splits `text` into its subject and prose.
    ///
    /// The prose leaves out:
    ///
    /// - the comments that git adds, and the diff that `git commit --verbose` adds after its scissors line;
    /// - the type and scope of the subject, or all of a subject that git generated;
    /// - trailers such as `Signed-off-by`.
    fn new(text: &'a str) -> Message<'a> {
        let mut message = Message { subject: None, prose: Vec::new() };
        let scissors = regex!(r"^\S+ -{24} >8 -{24}$");
        for (n, line) in (1..).zip(text.lines()).take_while(|(_, line)| !scissors.is_match(line)) {
            if line.starts_with('#') {
                message.prose.push((n, ""));
            } else if message.subject.is_none() && !line.trim().is_empty() {
                message.subject = Some((n, line));
                let start = header(line).map_or(0, |h| h.end);
                // The empty line keeps a body on the next line out of the paragraph of the subject.
                message.prose.extend([(n, if is_generated(line) { "" } else { &line[start..] }), (n, "")]);
            } else {
                let trailer = regex!(r"^[A-Z][A-Za-z]*(?:-[A-Za-z]+)+: ").is_match(line);
                message.prose.push((n, if trailer { "" } else { line }));
            }
        }
        message
    }
}

/// Whether git generated `subject` for a merge, a revert or a commit that a rebase squashes.
fn is_generated(subject: &str) -> bool {
    ["Merge ", "Revert \"", "Reapply \"", "fixup! ", "squash! ", "amend! "].iter().any(|p| subject.starts_with(p))
}

/// The type and scope at the start of a subject.
struct Header<'a> {
    kind: &'a str,
    scope: Option<&'a str>,
    /// The offset of the text after the colon and spaces.
    end: usize,
}

/// Parses `type: ` or `type(scope): ` at the start of `subject`.
///
/// The colon may follow a `!`, which marks a breaking change.
fn header(subject: &str) -> Option<Header<'_>> {
    let caps = regex!(r"^([A-Za-z]+)(?:\(([^()]+)\))?!?: +").captures(subject)?;
    let end = caps[0].len();
    let kind = caps.get(1)?.as_str();
    (end < subject.len()).then_some(Header { kind, scope: caps.get(2).map(|m| m.as_str()), end })
}

/// Finds an invalid type or scope in `subject`.
///
/// A subject that git generated is always valid. Any other subject may leave out its scope, and may have a list of scopes separated by commas.
fn check_subject(line: usize, subject: &str, scopes: &[String]) -> Option<Found> {
    if is_generated(subject) {
        return None;
    }
    let types = TYPES.join(", ");
    let Some(header) = header(subject) else {
        let message = format!("start with `type: ` or `type(scope): `, where the type is one of {types}");
        return Some((line, "commit type", message, true));
    };
    if !TYPES.contains(&header.kind) {
        return Some((line, "commit type", format!("\"{}\" is not one of {types}", header.kind), true));
    }
    let mut names = header.scope?.split(',').map(str::trim);
    let unknown = names.find(|name| !scopes.is_empty() && !scopes.iter().any(|s| s == name))?;
    Some((line, "commit scope", format!("\"{unknown}\" is not one of {}", scopes.join(", ")), true))
}
