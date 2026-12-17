//! The rulesets that prosecop checks against, built in or read from a directory, and the kinds of text they check.
//!
//! A built-in ruleset is named for the writer whose habits it targets, at a generation, such as `claude@5` for the
//! Claude 5 models. Its files live in a directory of that name and are compiled into the binary. A directory of a
//! repository's own rules has the same layout, and is named by its path.
//!
//! The rulesets `rust` and `python` are named for a language instead. Each turns on the named rules of the docs of its
//! language, which the [`crate::shape`] check knows.

use std::path::Path;

/// A kind of text that a ruleset checks, by the file of its rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Identifiers,
    Docs,
    /// The string literals of code that are shaped like sentences, such as messages.
    Strings,
    /// The docs of Rust code, checked for the named rules that a ruleset turns on.
    Rust,
    /// The docstrings of Python code, checked for the named rules that a ruleset turns on.
    Python,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Identifiers, Kind::Docs, Kind::Strings, Kind::Rust, Kind::Python];

    /// Maps this kind to the name of its rules file, such as `docs.txt`.
    pub fn file(self) -> &'static str {
        match self {
            Kind::Identifiers => "identifiers.txt",
            Kind::Docs => "docs.txt",
            Kind::Strings => "strings.txt",
            Kind::Rust => "rust.txt",
            Kind::Python => "python.txt",
        }
    }

    /// Derives the name of the advice file from the rules file, as in `docs-advice.txt` for `docs.txt`.
    pub fn advice_file(self) -> String {
        self.file().replace(".txt", "-advice.txt")
    }

    /// The kind whose file `name` is, with or without its `.txt`.
    fn from_file(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.file() == name || kind.file().strip_suffix(".txt") == Some(name))
    }

    /// Finds the kind whose rules file `path` names, with or without its `.txt`, or names `arg` in an error.
    fn from_path(path: &Path, arg: &str) -> Result<Kind, String> {
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        Kind::from_file(&name).ok_or_else(|| format!("{arg}: a rules file is {}", files()))
    }
}

/// A ruleset read from a built-in or a directory.
#[derive(Default)]
pub struct Ruleset {
    pub name: String,
    /// One forbidden word per line, then any of these, then `# reason`.
    ///
    /// - `except PATH ...` allows the word under each path.
    /// - `allow COMPOUND|CONTEXT ...` allows the word in each compound or context.
    /// - `only CONTEXT ...` allows the word outside those contexts, file names included.
    ///
    /// A word written `=least` is forbidden only as a whole name, such as `least`, and not in a compound such as
    /// `least_squares`.
    pub identifiers: Option<String>,
    /// The rules found by pattern in docs, in the format that `claude@5/docs.txt` describes.
    pub docs: Option<String>,
    /// The rules found by pattern in string literals, in the format of `docs`.
    pub strings: Option<String>,
    /// The names of the rules of Rust docs that are on, in the format that `rust/rust.txt` describes.
    pub rust: Option<String>,
    /// The names of the rules of Python docstrings that are on, in the format of `rust`.
    pub python: Option<String>,
    /// The advice of each kind in the order of [`Kind::ALL`], printed after the broken rules of that kind found.
    pub advice: [String; 5],
}

impl Ruleset {
    /// The advice printed after the broken rules of `kind` found, which is empty where the ruleset has none.
    pub fn advice(&self, kind: Kind) -> &str {
        &self.advice[kind as usize]
    }

    /// Selects the rules text that this ruleset has for `kind`, or `None` where it does not have a file of them.
    pub fn rules(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::Identifiers => self.identifiers.as_deref(),
            Kind::Docs => self.docs.as_deref(),
            Kind::Strings => self.strings.as_deref(),
            Kind::Rust => self.rust.as_deref(),
            Kind::Python => self.python.as_deref(),
        }
    }
}

/// The built-in rulesets, by name, with the text of their files.
const BUILT_IN: &[(&str, &[(&str, &str)])] = &[
    (
        "claude@5",
        &[
            ("identifiers.txt", include_str!("claude@5/identifiers.txt")),
            ("docs.txt", include_str!("claude@5/docs.txt")),
            ("strings.txt", include_str!("claude@5/strings.txt")),
            ("identifiers-advice.txt", include_str!("claude@5/identifiers-advice.txt")),
            ("strings-advice.txt", include_str!("claude@5/strings-advice.txt")),
            ("docs-advice.txt", include_str!("claude@5/docs-advice.txt")),
        ],
    ),
    ("rust", &[("rust.txt", include_str!("rust/rust.txt")), ("rust-advice.txt", include_str!("rust/rust-advice.txt"))]),
    (
        "python",
        &[
            ("python.txt", include_str!("python/python.txt")),
            ("python-advice.txt", include_str!("python/python-advice.txt")),
        ],
    ),
];

/// Resolves `arg` to a list of rulesets, each with one kind where its part of `arg` names a rules file.
///
/// - An `arg` that is a path which exists names one ruleset, even where the path has a comma.
/// - Any other `arg` is a list of rulesets separated by commas, such as `claude@5,rust,python`.
/// - A ruleset may be in the list only once.
pub fn resolve_list(arg: &str) -> Result<Vec<(Ruleset, Option<Kind>)>, String> {
    if Path::new(arg).exists() {
        return Ok(vec![resolve(arg)?]);
    }
    let mut rulesets: Vec<(Ruleset, Option<Kind>)> = Vec::new();
    for part in arg.split(',').map(str::trim) {
        if part.is_empty() {
            return Err(format!("{arg} has an empty ruleset between its commas"));
        }
        let (ruleset, kind) = resolve(part)?;
        if rulesets.iter().any(|(r, k)| r.name == ruleset.name && (k.is_none() || kind.is_none() || *k == kind)) {
            return Err(format!("{arg} names the rules of {} more than once", ruleset.name));
        }
        rulesets.push((ruleset, kind));
    }
    Ok(rulesets)
}

/// Resolves `arg` to a ruleset, and to one kind where `arg` names a rules file.
///
/// - A path that exists is a directory of rules. A path whose directory exists names one rules file in that
///   directory, which may be missing.
/// - Any other argument is a built-in name, such as `claude@5`, or a built-in name and a file, such as
///   `claude@5/docs.txt`.
/// - A rules file may be named without its `.txt`, such as `claude@5/docs`.
pub fn resolve(arg: &str) -> Result<(Ruleset, Option<Kind>), String> {
    let path = Path::new(arg);
    let in_dir = path.parent().is_some_and(|p| p.is_dir()) && path.file_name().is_some_and(|n| n != "..");
    if path.exists() || in_dir && !arg.ends_with('/') {
        let (dir, kind) = match path.is_dir() {
            true => (path, None),
            false => (path.parent().unwrap_or(Path::new(".")), Some(Kind::from_path(path, arg)?)),
        };
        let read = |name: &str| {
            let file = dir.join(name);
            file.exists().then(|| std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display())))
        };
        let mut ruleset = Ruleset {
            name: dir.display().to_string(),
            identifiers: read(Kind::Identifiers.file()).transpose()?,
            docs: read(Kind::Docs.file()).transpose()?,
            strings: read(Kind::Strings.file()).transpose()?,
            rust: read(Kind::Rust.file()).transpose()?,
            python: read(Kind::Python.file()).transpose()?,
            advice: Default::default(),
        };
        for kind in Kind::ALL {
            ruleset.advice[kind as usize] = read(&kind.advice_file()).transpose()?.unwrap_or_default();
        }
        if Kind::ALL.into_iter().all(|kind| ruleset.rules(kind).is_none()) {
            return Err(format!("{arg} has no rules: expected {}", files()));
        }
        return Ok((ruleset, kind));
    }
    let (name, file) = arg.split_once('/').map_or((arg, None), |(n, f)| (n, Some(f)));
    let Some((name, files)) = BUILT_IN.iter().find(|(n, _)| *n == name) else {
        let names: Vec<&str> = BUILT_IN.iter().map(|(n, _)| *n).collect();
        return Err(format!(
            "{arg} is not a built-in ruleset or a path.\n\nBuilt-in rulesets:\n  {}",
            names.join("\n  ")
        ));
    };
    let kind = file.map(|f| Kind::from_path(Path::new(f), arg)).transpose()?;
    let text = |file: &str| files.iter().find(|(f, _)| *f == file).map(|(_, text)| text.to_string());
    let ruleset = Ruleset {
        name: name.to_string(),
        identifiers: text(Kind::Identifiers.file()),
        docs: text(Kind::Docs.file()),
        strings: text(Kind::Strings.file()),
        rust: text(Kind::Rust.file()),
        python: text(Kind::Python.file()),
        advice: Kind::ALL.map(|kind| text(&kind.advice_file()).unwrap_or_default()),
    };
    Ok((ruleset, kind))
}

/// Lists the names of the rules files of every kind as a phrase of English, such as "a.txt, b.txt or c.txt".
fn files() -> String {
    let names: Vec<&str> = Kind::ALL.into_iter().map(Kind::file).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => names.concat(),
    }
}
