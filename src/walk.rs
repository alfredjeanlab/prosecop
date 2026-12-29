//! A walk over the files that a command picks from the current directory, and their text.

use std::borrow::Cow;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use ignore::overrides::{Override, OverrideBuilder};
use ignore::{WalkBuilder, WalkState};

use crate::context::Context;
use crate::lex::Lang;

/// The most threads that walk and check files before they add more system time than they save wall time.
const THREADS: usize = 4;
/// The most paths that are checked without the walker where every one is a file.
const DIRECT_FILES: usize = 8;
/// The bytes that start a valid `CACHEDIR.TAG` by <https://bford.info/cachedir/>.
const CACHE_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// The options and paths of a command line that pick the files that a check walks and add to its rules.
#[derive(Clone, Default)]
pub struct Options {
    /// The paths to walk, in the order of the command line.
    pub paths: Vec<String>,
    /// The globs of `--exclude`.
    pub excludes: Vec<String>,
    /// The suffixes of `--ext`, or `None` for every suffix that a check reads.
    ///
    /// Each suffix has its dot, except a file name such as `Dockerfile`, which picks files by name.
    pub suffixes: Option<Vec<String>>,
    /// The words of `--forbid` that an identifier may not have.
    pub forbid: Vec<String>,
    /// The words and compounds of `--allow` that an identifier may have.
    pub allow: Vec<Allow>,
}

/// A word or compound of `--allow`, such as `given`, `given@local` or `given:specs`.
#[derive(Clone)]
pub struct Allow {
    /// The words of the compound in lowercase, or the one word.
    pub compound: Vec<String>,
    /// The context where it is allowed, or `None` for every context and for file names.
    pub context: Option<Context>,
    /// The files where it is allowed, or `None` for every file.
    pub files: Option<Globs>,
}

impl Allow {
    /// Parses `WORD[@CONTEXT][:GLOB]` or `COMPOUND[@CONTEXT][:GLOB]`.
    ///
    /// A path without a word is an error, because in `given:src/a,src/b` the comma starts a new entry.
    fn parse(entry: &str) -> Result<Allow, String> {
        let (word, glob) = entry.split_once(':').map_or((entry, None), |(w, g)| (w.trim(), Some(g.trim())));
        let (word, context) = word.split_once('@').map_or((word, None), |(w, c)| (w, Some(c)));
        if word.is_empty() || word.contains(['/', '.', '*']) || glob == Some("") {
            return Err(format!("--allow {entry}: expected WORD[@CONTEXT][:GLOB], such as given@local or given:specs"));
        }
        let context = context.map(Context::from_word).transpose().map_err(|e| format!("--allow {entry}: {e}"))?;
        let files = glob.map(|g| Globs::new(Path::new("."), &[g])).transpose()?;
        Ok(Allow { compound: word.to_lowercase().split('_').map(String::from).collect(), context, files })
    }

    /// Whether the entry allows its compound in `context` of the file at `path`.
    ///
    /// A file name has no context, so an entry with a context never allows it.
    pub fn applies(&self, path: &str, context: Option<Context>) -> bool {
        (self.context.is_none() || self.context == context) && self.files.as_ref().is_none_or(|f| f.matches(path))
    }
}

/// Globs of files and folders in the syntax of `.gitignore`.
#[derive(Clone)]
pub struct Globs(Override);

impl Globs {
    /// Builds globs that are matched as text after `root`.
    pub fn new(root: &Path, globs: &[impl AsRef<str>]) -> Result<Globs, String> {
        let mut overrides = OverrideBuilder::new(root);
        for glob in globs {
            overrides.add(&format!("!{}", display(Path::new(glob.as_ref())))).map_err(|e| e.to_string())?;
        }
        Ok(Globs(overrides.build().map_err(|e| e.to_string())?))
    }

    /// Whether a glob matches the file at `path` or a folder that contains it.
    ///
    /// An absolute path under the current directory is matched relative to it.
    pub fn matches(&self, path: &str) -> bool {
        let path = Path::new(path);
        let current = path.is_absolute().then(std::env::current_dir).and_then(Result::ok);
        let path = current.and_then(|dir| path.strip_prefix(dir).ok()).unwrap_or(path);
        path.ancestors().enumerate().any(|(depth, p)| self.0.matched(p, depth > 0).is_ignore())
    }
}

impl Options {
    /// Parses the options and paths that follow the ruleset on a command line.
    ///
    /// - The value of an option follows `=` or comes as the next argument, and it is a list separated by commas.
    /// - A suffix of `--ext` without its dot gets one, unless it is a name of files such as `Dockerfile`.
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut options = Options::default();
        let mut allow = Vec::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let (flag, value) = arg.split_once('=').map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
            let list = match flag {
                "--ext" => options.suffixes.get_or_insert_default(),
                "--exclude" => &mut options.excludes,
                "--forbid" => &mut options.forbid,
                "--allow" => &mut allow,
                _ if arg.starts_with("--") => return Err(format!("unknown option {arg}\n{}", crate::USAGE)),
                _ => {
                    options.paths.push(arg.clone());
                    continue;
                }
            };
            let value = value.or_else(|| args.next().map(String::as_str)).ok_or(format!("{flag} needs a value"))?;
            list.extend(value.split(',').map(str::trim).filter(|v| !v.is_empty()).map(String::from));
        }
        options.allow = allow.iter().map(|entry| Allow::parse(entry)).collect::<Result<_, _>>()?;
        for suffix in options.suffixes.iter_mut().flatten() {
            if Lang::from_name(suffix).is_none() {
                *suffix = format!(".{}", suffix.trim_start_matches('.'));
            }
        }
        Ok(options)
    }

    /// These options with only the suffixes of `--ext` that `reads`, or `None` where `--ext` names only others.
    pub fn reading(&self, reads: fn(Lang) -> bool) -> Option<Options> {
        let mut options = self.clone();
        if let Some(suffixes) = &mut options.suffixes {
            suffixes.retain(|s| reads_suffix(s, reads));
            if suffixes.is_empty() {
                return None;
            }
        }
        Some(options)
    }
}

/// Whether the files of `suffix`, such as `.rs` or `Dockerfile`, are of a language that `reads`.
pub fn reads_suffix(suffix: &str, reads: fn(Lang) -> bool) -> bool {
    let name = if suffix.starts_with('.') { format!("x{suffix}") } else { suffix.to_string() };
    Lang::from_name(&name).is_some_and(reads)
}

/// Whether the file at `path` has `suffix`, or is named `suffix` with or without a suffix of its own.
pub fn has_suffix(path: &str, suffix: &str) -> bool {
    if suffix.starts_with('.') {
        return path.ends_with(suffix);
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_prefix(suffix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The directory that a check runs from.
///
/// A path on the command line is read from this directory. The walk honors `.gitignore` files only inside a git
/// work tree, which the walker finds by looking for `.git` in this directory and those above it.
#[derive(Default)]
pub struct Root {
    /// The directory, or an empty path for the current directory.
    pub path: PathBuf,
}

impl Root {
    /// The root at `path`.
    #[cfg(test)]
    pub fn at(path: PathBuf) -> Root {
        Root { path }
    }

    /// Calls `check` with each file that `options` pick and returns the results with their paths in order.
    ///
    /// `check` also takes a buffer that it may reuse for the text of each file on a thread. With no paths, the walk
    /// starts at the root. A file under two of the paths is checked twice but listed once.
    ///
    /// The walk skips a directory with a valid `CACHEDIR.TAG`, such as the `target` of Cargo. A path that names such a
    /// directory or is inside it is still walked.
    pub fn walk<R: Send>(
        &self,
        options: &Options,
        check: impl Fn(&str, &mut Vec<u8>) -> R + Sync,
    ) -> Result<Vec<(String, R)>, String> {
        let (excludes, suffixes) = (&options.excludes, &options.suffixes);
        let mut paths: Vec<String> = options.paths.iter().map(|p| self.relative(&self.path.join(p))).collect();
        if paths.is_empty() {
            paths.push(".".into());
        }
        let picked = |path: &str| suffixes.as_ref().is_none_or(|s| s.iter().any(|s| has_suffix(path, s)));
        let roots: Vec<PathBuf> = paths.iter().map(|p| self.path.join(p)).collect();
        let mut found = Vec::new();
        // A few files are checked on this thread, since starting the walker's threads takes longer.
        if roots.len() <= DIRECT_FILES && roots.iter().all(|r| r.is_file()) {
            let mut buffer = Vec::new();
            found.extend(paths.into_iter().filter(|p| picked(p)).map(|p| (check(&p, &mut buffer), p)));
        } else {
            // The globs are matched as text after the root, which is `.` for the current directory.
            let top = if self.path.as_os_str().is_empty() { Path::new(".") } else { &self.path };
            let Globs(overrides) = Globs::new(top, excludes)?;
            let mut builder = WalkBuilder::new(&roots[0]);
            for root in &roots[1..] {
                builder.add(root);
            }
            builder.hidden(false).threads(THREADS).overrides(overrides).filter_entry(|e| {
                e.file_name() != ".git" && !(e.file_type().is_some_and(|t| t.is_dir()) && is_cache(e.path()))
            });
            let all = Mutex::new(Vec::new());
            builder.build_parallel().run(|| {
                let mut buffer = Vec::new();
                let (all, check, picked) = (&all, &check, &picked);
                Box::new(move |entry| {
                    // Only regular files are opened, since opening a FIFO could block.
                    if let Ok(entry) = entry
                        && entry.file_type().is_some_and(|t| t.is_file())
                    {
                        let path = self.relative(entry.path());
                        if picked(&path) {
                            let result = check(&path, &mut buffer);
                            all.lock().unwrap_or_else(|e| e.into_inner()).push((result, path));
                        }
                    }
                    WalkState::Continue
                })
            });
            found = all.into_inner().unwrap_or_else(|e| e.into_inner());
        }
        found.sort_unstable_by(|a, b| a.1.cmp(&b.1));
        // A path under two of the paths that `args` name is walked twice.
        found.dedup_by(|a, b| a.1 == b.1);
        Ok(found.into_iter().map(|(result, path)| (path, result)).collect())
    }

    /// Formats `path` relative to the root, or unchanged where `path` is outside the root.
    fn relative(&self, path: &Path) -> String {
        display(path.strip_prefix(&self.path).unwrap_or(path))
    }
}

/// Whether the directory at `path` has a `CACHEDIR.TAG` with a valid signature.
fn is_cache(path: &Path) -> bool {
    let tag = path.join("CACHEDIR.TAG");
    // Only a regular file is opened, since opening a FIFO could block.
    if !tag.is_file() {
        return false;
    }
    let mut signature = [0; CACHE_SIGNATURE.len()];
    File::open(tag).and_then(|mut f| f.read_exact(&mut signature)).is_ok() && signature == CACHE_SIGNATURE
}

/// Normalizes `path` by removing `.` segments, or returns `.` for an empty path.
/// Segments are separated by `/` on every platform.
fn display(path: &Path) -> String {
    let parts: PathBuf = path.components().filter(|c| *c != Component::CurDir).collect();
    match parts.as_os_str().is_empty() {
        true => ".".into(),
        false if cfg!(windows) => parts.to_string_lossy().replace('\\', "/"),
        false => parts.to_string_lossy().into_owned(),
    }
}

/// Reads the file at `path` under `root` into `buffer`, and returns its text with each line break as `\n`.
///
/// It returns `None` where the file cannot be read or is not a regular file. It replaces each sequence of bytes that is
/// not UTF-8 with U+FFFD.
pub fn read<'a>(root: &Path, path: &str, buffer: &'a mut Vec<u8>) -> Option<Cow<'a, str>> {
    let file = File::open(root.join(path)).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    buffer.clear();
    buffer.reserve_exact(metadata.len() as usize);
    // Reading through `take` stops at the size without another read call to find the end.
    file.take(metadata.len()).read_to_end(buffer).ok()?;
    let text = match std::str::from_utf8(buffer) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => String::from_utf8_lossy(buffer),
    };
    if memchr::memchr(b'\r', text.as_bytes()).is_none() {
        return Some(text);
    }
    Some(Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n")))
}
