use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Output;
use crate::rules::{self, Kind, Ruleset};
use crate::walk::{Globs, Options, Root};

const WORDS: &str = "kept  # a vague participle\nheld except lib/vendored/  # a vague participle\n\
                     made allow made_up  # a vague participle\n=least  # a vague bound\n";

/// Builds the ruleset `test@1` with only the forbidden words of [`WORDS`].
fn ruleset() -> Ruleset {
    Ruleset {
        name: "test@1".into(),
        identifiers: Some(WORDS.into()),
        docs: None,
        strings: None,
        rust: None,
        python: None,
        advice: ["Rename it.\n".into(), String::new(), String::new(), String::new(), String::new()],
    }
}

/// A temporary directory that is removed when it drops.
struct Tree(PathBuf);

impl Tree {
    /// Creates a git work tree with `files` staged.
    fn new(files: &[(&str, &str)]) -> Tree {
        let tree = Tree::plain(files);
        for args in [&["init", "-q"][..], &["add", "-A"]] {
            assert!(Command::new("git").args(args).current_dir(&tree.0).status().unwrap().success());
        }
        tree
    }

    /// Creates a tree of `files` outside a git work tree.
    ///
    /// Its name has the process ID and a counter, so that tests running at once do not share a tree.
    fn plain(files: &[(&str, &str)]) -> Tree {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("prosecop-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let tree = Tree(std::env::temp_dir().join(name));
        std::fs::create_dir_all(&tree.0).unwrap();
        for (path, text) in files {
            let path = tree.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        tree
    }

    /// What `prosecop` reports for `args`, or why it fails.
    fn try_run(&self, args: &[&str]) -> Result<Output, String> {
        crate::run(&Root::at(self.0.clone()), &args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    fn run(&self, args: &[&str]) -> Output {
        self.try_run(args).unwrap()
    }

    /// What the check of identifiers reports with [`ruleset`] for `args`.
    fn code(&self, args: &[&str]) -> Output {
        self.code_in(&self.0, args)
    }

    /// What the check of identifiers reports with [`ruleset`] for `args`, run from the directory `dir`.
    fn code_in(&self, dir: &std::path::Path, args: &[&str]) -> Output {
        let options = Options::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap();
        let ruleset = ruleset();
        let checks = [(&ruleset, Kind::Identifiers, options.suffixes.clone())];
        crate::check(&checks, &Root::at(dir.to_path_buf()), &options).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Returns the lines that the check of identifiers reports with [`ruleset`] for the one file `path` with `text`.
fn code(path: &str, text: &str) -> Vec<String> {
    Tree::new(&[(path, text)]).code(&[]).stdout.lines().map(String::from).collect()
}

/// The rules as `line: verdict: rule` that `claude@5/docs.txt` reports for the one file `path` with `text`.
fn docs(path: &str, text: &str) -> Vec<String> {
    let tree = Tree::new(&[(path, text)]);
    let out = tree.run(&["claude@5/docs.txt", tree.0.join(path).to_str().unwrap()]).stdout;
    let rule = |l: &str| l.splitn(5, ": ").take(3).collect::<Vec<_>>().join(": ");
    out.lines().map(|l| rule(l.strip_prefix(path).unwrap().strip_prefix(':').unwrap())).collect()
}

/// The rules as `line: verdict: rule` that the ruleset `rules` reports for the one file `path` with `text`.
fn shape(rules: &str, path: &str, text: &str) -> Vec<String> {
    let tree = Tree::new(&[(path, text)]);
    let out = tree.run(&[rules, tree.0.join(path).to_str().unwrap()]).stdout;
    let rule = |l: &str| l.splitn(5, ": ").take(3).collect::<Vec<_>>().join(": ");
    out.lines().map(|l| rule(l.strip_prefix(path).unwrap().strip_prefix(':').unwrap())).collect()
}

/// The messages as `line: message` that `rust_possessive_of` reports for the Rust file `text`.
fn possessive(text: &str) -> Vec<String> {
    rust_messages("rust_possessive_of", text)
}

/// Runs the ruleset `rust` on the Rust file `text` and lists what `rule` reports as `line: message`.
fn rust_messages(rule: &str, text: &str) -> Vec<String> {
    let tree = Tree::new(&[("x.rs", text)]);
    let out = tree.run(&["rust", tree.0.join("x.rs").to_str().unwrap()]).stdout;
    out.lines()
        .filter_map(|l| {
            let (place, message) = l.split_once(&format!(": reject: {rule}: "))?;
            Some(format!("{}: {message}", place.rsplit(':').next()?))
        })
        .collect()
}

/// The rules as `line: rule` that `claude@5/strings.txt` reports for the one file `path` with `text`.
fn strings(path: &str, text: &str) -> Vec<String> {
    let tree = Tree::new(&[(path, text)]);
    let out = tree.run(&["claude@5/strings.txt", tree.0.join(path).to_str().unwrap()]).stdout;
    let rule = |l: &str| {
        let fields: Vec<&str> = l.splitn(4, ": ").collect();
        format!("{}: {}", fields[0].rsplit(':').next().unwrap(), fields[2])
    };
    out.lines().map(rule).collect()
}

#[test]
fn code_finds_forbidden_words_in_identifiers_and_file_names() {
    let found = code("desk/kept_file.rs", "fn main() {\n    let heldValue = 1;\n}\n");
    assert_eq!(found, ["desk/kept_file.rs:1: kept in kept_file.rs", "desk/kept_file.rs:2: held in heldValue"]);
}

#[test]
fn code_allows_a_word_under_its_paths_and_in_its_compounds() {
    assert!(code("lib/vendored/x.rs", "fn held() {}\n").is_empty());
    assert_eq!(code("desk/x.py", "made_up = 1\nmade = 2\n"), ["desk/x.py:2: made in made"]);
}

#[test]
fn code_allows_a_word_in_the_files_that_a_glob_of_its_entry_matches() {
    let text = "let kept = 1;\n";
    let tree = Tree::new(&["a/x.tsx", "a/x.ts", "b/c/x.ts", "tsx/x.js"].map(|p| (p, text)));
    let rules = tree.0.join("rules/house");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(rules.join("identifiers.txt"), "kept except *.tsx b/**/*.ts  # a vague participle\n").unwrap();
    let out = tree.run(&[rules.to_str().unwrap(), "a", "b", "tsx"]);
    assert_eq!(out.stdout, "a/x.ts:1: kept in kept\ntsx/x.js:1: kept in kept\n");
    std::fs::write(rules.join("identifiers.txt"), "kept except *.{tsx  # a vague participle\n").unwrap();
    let error = tree.try_run(&[rules.to_str().unwrap(), "a"]).err().unwrap();
    assert!(error.contains("identifiers.txt:1: "), "{error}");
}

#[test]
fn the_built_in_ruleset_allows_aside_only_in_files_of_markup() {
    let text = "const x = <aside></aside>;\n";
    let files = ["a/x.jsx", "a/x.tsx", "a/x.js", "a/x.ts"].map(|p| (p, text));
    let out = Tree::new(&files).run(&["claude@5/identifiers"]).stdout;
    let mut paths: Vec<&str> = out.lines().map(|l| l.split(':').next().unwrap()).collect();
    paths.dedup();
    assert_eq!(paths, ["a/x.js", "a/x.ts"]);
}

#[test]
fn code_finds_an_exact_word_only_as_a_whole_name() {
    let rust = "fn least() {}\nfn least_squares() {}\nconst LEAST: u8 = 1;\nfn atLeast() {}\n";
    assert_eq!(code("desk/x.rs", rust), ["desk/x.rs:1: least in least", "desk/x.rs:3: least in LEAST"]);
    assert_eq!(code("desk/least.rs", "fn f() {}\n"), ["desk/least.rs:1: least in least.rs"]);
    assert!(code("desk/least_squares.rs", "fn f() {}\n").is_empty());
}

#[test]
fn code_skips_comments_strings_and_tests() {
    let rust = "// kept\n/* a /* kept */ kept */\nfn f() { \"kept\"; r#\"kept\"#; 'k'; }\n#[test]\nfn kept() {}\n\
                #[tokio::test]\nasync fn kept_async() {}\n";
    assert!(code("desk/x.rs", rust).is_empty());
    assert!(code("desk/x.py", "# kept\ns = 'kept'\ndef test_kept():\n    \"\"\"kept\"\"\"\n").is_empty());
    assert!(code("desk/x.ts", "// kept\nconst s = `kept ${1}`; /* kept */\n").is_empty());
}

#[test]
fn code_exempts_a_function_inside_a_macro_that_makes_tests() {
    let rust = "macro_rules! cases {\n    ($n:ident) => { #[test] fn $n() {} };\n}\ncases! { fn kept() {} }\n\
                other! { fn kept() {} }\n";
    assert_eq!(code("desk/x.rs", rust), ["desk/x.rs:5: kept in kept"]);
}

#[test]
fn code_checks_the_named_directories_outside_excludes_and_prints_the_identifiers_advice() {
    let tree = Tree::new(&[("a/kept.rs", "fn f() {}\n"), ("a/vendor/kept.rs", ""), ("b/kept.rs", "")]);
    let out = tree.code(&["a", "--exclude", "a/vendor"]);
    assert_eq!(out.stdout, "a/kept.rs:1: kept in kept.rs\n");
    assert!(out.failed && out.stderr.contains("of test@1") && out.stderr.ends_with("Rename it.\n"));
}

#[test]
fn code_allows_a_word_only_in_the_files_that_its_glob_matches() {
    let text = "fn f(kept: u8, held_kib: u8, held_mib: u8) {}\n";
    let paths = ["a/b/x.rs", "a/y.rs", "ab/x.rs", "c.rs"];
    let tree = Tree::new(&paths.map(|p| (p, text)));
    let rejected_paths = |args: &[&str]| -> Vec<String> {
        let out = tree.code(args).stdout;
        out.lines().filter_map(|l| l.strip_suffix(":1: kept in kept")).map(String::from).collect()
    };
    assert_eq!(rejected_paths(&["--allow", "kept:a"]), ["ab/x.rs", "c.rs"]);
    assert_eq!(rejected_paths(&["--allow", "kept:./a/"]), ["ab/x.rs", "c.rs"]);
    assert_eq!(rejected_paths(&["--allow=Kept:a/y.rs,kept:c.rs"]), ["a/b/x.rs", "ab/x.rs"]);
    assert_eq!(rejected_paths(&["--allow", "kept:x.rs"]), ["a/y.rs", "c.rs"]);
    assert_eq!(rejected_paths(&["--allow", "kept:a/*.rs"]), ["a/b/x.rs", "ab/x.rs", "c.rs"]);
    assert!(rejected_paths(&["--allow", "kept:*"]).is_empty());
    // A file that is named on the command line is matched by the same path as a file of the walk.
    assert_eq!(rejected_paths(&["a/y.rs", "c.rs", "--allow", "kept:a"]), ["c.rs"]);

    let out = tree.code(&["a/y.rs", "c.rs", "--allow", "kept,held_kib:a"]).stdout;
    let expected = ["a/y.rs:1: held in held_mib", "c.rs:1: held in held_kib", "c.rs:1: held in held_mib"];
    assert_eq!(out.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn code_allows_a_word_only_in_the_context_after_its_at_sign() {
    let text = "struct Kept { kept: u8 }\nfn kept(kept_kib: u8) {\n    let kept = 1;\n}\n";
    let tree = Tree::new(&[("a/kept.rs", text), ("b/x.rs", text)]);
    let rejected = |entries: &str, path: &str| -> Vec<String> {
        let out = tree.code(&[path, "--allow", entries]).stdout;
        out.lines().map(|l| l.strip_prefix(path).unwrap().to_string()).collect()
    };
    let (kind, field, function) = (":1: kept in Kept", ":1: kept in kept", ":2: kept in kept");
    let (parameter, local) = (":2: kept in kept_kib", ":3: kept in kept");
    assert_eq!(rejected("kept@local", "b/x.rs"), [kind, field, function]);
    assert_eq!(rejected("kept@local,kept@field", "b/x.rs"), [kind, function]);
    assert_eq!(rejected("kept@type,kept@function", "b/x.rs"), [field, parameter, local]);
    assert_eq!(rejected("kept_kib@local", "b/x.rs"), [kind, field, function, local]);
    assert_eq!(rejected("kept_kib@field", "b/x.rs"), [kind, field, function, parameter, local]);
    // The context and the glob must both match.
    assert_eq!(rejected("kept@local:b", "b/x.rs"), [kind, field, function]);
    assert_eq!(rejected("kept@local:a", "b/x.rs"), [kind, field, function, parameter, local]);
    // A file name has no context.
    let all = "kept@local,kept@field,kept@type,kept@function";
    assert_eq!(rejected(all, "a/kept.rs"), [":1: kept in kept.rs"]);
}

#[test]
fn an_entry_of_allow_needs_a_known_context_after_its_at_sign() {
    let tree = Tree::new(&[("a/x.rs", "fn f() {}\n")]);
    for entry in ["kept@locla", "kept@", "kept@:a"] {
        let error = tree.try_run(&["claude@5", "--allow", entry]).err().unwrap();
        assert!(error.contains("is not a context, which is one of local, function, type, field"), "{error}");
    }
}

#[test]
fn a_glob_matches_an_absolute_path_only_under_the_current_directory() {
    let globs = Globs::new(std::path::Path::new("."), &["a"]).unwrap();
    let current = std::env::current_dir().unwrap();
    assert!(globs.matches(current.join("a/x.rs").to_str().unwrap()));
    assert!(!globs.matches(current.join("b/x.rs").to_str().unwrap()));
    assert!(!globs.matches("/b/x.rs"));
}

#[test]
fn the_built_in_ruleset_allows_bring_only_in_bring_to_front() {
    let text = "fn bring_to_front() {}\nfn bringToFront() {}\nfn bring_rows() {}\n";
    let out = Tree::new(&[("a/x.rs", text)]).run(&["claude@5/identifiers"]);
    assert_eq!(out.stdout, "a/x.rs:3: bring in bring_rows\n");
}

#[test]
fn an_entry_of_allow_needs_a_word_and_a_glob_after_its_colon() {
    let tree = Tree::new(&[("a/x.rs", "fn f() {}\n")]);
    for entry in [":a", "@local", "kept:", "kept:a,b/c", "x.rs"] {
        let error = tree.try_run(&["claude@5", "--allow", entry]).err().unwrap();
        assert!(error.contains("expected WORD[@CONTEXT][:GLOB]"), "{error}");
    }
}

#[test]
fn the_built_in_ruleset_parses_every_word_with_a_reason() {
    let (claude, _) = rules::resolve("claude@5").unwrap();
    let lines = claude.identifiers.as_deref().unwrap().lines().filter(|l| !l.trim().is_empty());
    assert!(lines.clone().count() > 0 && lines.clone().all(|l| l.contains("  # ")));
    assert!(!Tree::new(&[("a/x.rs", "/// One.\nfn f() {}\n")]).run(&["claude@5"]).failed);
}

#[test]
fn docs_checks_the_shape_of_a_rust_doc() {
    let long = "/// Line.\n///\n".repeat(20) + "fn f() {}\n";
    assert!(docs("x.rs", &long).is_empty());
    assert!(docs("x.rs", "/// One. Two.\nfn f() {}\n").is_empty());
    assert_eq!(docs("x.rs", "/// The test.\n#[test]\nfn f() {}\n"), Vec::<String>::new());
    assert!(docs("tests/x.rs", "//! A test module.\n").is_empty());
    let each = "/// One.\n///\n/// It reads each row and each column.\nfn f() {}\n";
    assert_eq!(docs("x.rs", each), ["3: reject: each chain"]);
    let words = "/// One.\n///\n/// It".to_string() + &" reads".repeat(30) + ".\nfn f() {}\n";
    assert_eq!(docs("x.rs", &words), ["3: reject: long sentence"]);
}

#[test]
fn rust_checks_the_summary_of_a_doc() {
    assert!(shape("rust", "x.rs", "/// One. Two.\nfn f() {}\n").is_empty());
    assert_eq!(shape("rust", "x.rs", "/// One. Two. Three.\nfn f() {}\n"), ["1: reject: rust_summary_sentence"]);
    assert!(shape("rust", "x.rs", "/// - One. Two. Three.\nfn f() {}\n").is_empty());
    let long = format!("/// It{}.\nfn f() {{}}\n", " reads".repeat(25));
    assert_eq!(shape("rust", "x.rs", &long), ["1: reject: rust_summary_words"]);
    assert!(shape("rust", "x.rs", &long.replace("///", "//!")).is_empty());
    assert!(shape("rust", "x.rs", "/// One.\n///\n/// Two. Three.\nfn f() {}\n").is_empty());
    let two = format!("/// One{}.\n/// Two{}.\nfn f() {{}}\n", " reads".repeat(12), " reads".repeat(12));
    assert_eq!(shape("rust", "x.rs", &two), ["1: reject: rust_summary_words"]);
}

#[test]
fn rust_rejects_a_summary_that_tacks_on_clauses_after_commas() {
    let clauses = |doc: &str| shape("rust", "x.rs", &format!("/// {doc}\nconst C: u8 = 0;\n"));
    let rejected = ["1: reject: rust_summary_clauses"];
    assert_eq!(clauses("The int of the first form, which is opaque, within the known range."), rejected);
    assert_eq!(clauses("Every version that a job reads, loaded once since versions never change."), rejected);
    assert_eq!(clauses("Reads the rows of the table, in order, for a view that shows them."), rejected);
    assert_eq!(clauses("The search is done. Every match is counted, with a few of them shown."), rejected);
    assert!(clauses("The search is done. Every match is counted and some are shown.").is_empty());
    assert!(clauses("Whether the replace row is open. It also previews each replacement.").is_empty());
    assert!(clauses("Empties the list, keeping its storage.").is_empty());
    assert!(clauses("Finds the best simplification of the given instruction, if there is one.").is_empty());
    assert!(clauses("Returns the next token of the stream, but stops at the end, returning nothing.").is_empty());
    assert!(clauses("Holiday schedules published by the Fed, the ECB, GOV.UK and the NYSE.").is_empty());
    assert!(clauses("A break after a short word that follows a comma, a semicolon or a full stop.").is_empty());
    assert_eq!(clauses("A break after a short word that follows a comma, a semicolon in most cases."), rejected);
    assert!(clauses("The rows of the table (sorted, kept, and named) that a view reads.").is_empty());
}

#[test]
fn rust_quotes_a_short_tacked_clause_for_deletion() {
    let short =
        crate::clauses::tacked("Anchors the cursor's place through the cell before it, where the line has one.");
    assert!(short.unwrap().ends_with("so shorten it by rewording, or by deleting \", where the line has one\""));
    let long = "Every version that a job reads, loaded once from the store at startup since versions never change.";
    assert!(crate::clauses::tacked(long).unwrap().ends_with("rather than move it to another sentence or paragraph"));
}

#[test]
fn rust_rejects_a_short_sentence_in_a_paragraph_of_its_own() {
    let doc = |text: &str| shape("rust", "x.rs", &format!("{text}\nconst C: u8 = 0;\n"));
    let split = "/// Returns the flurbular fitbaz.\n///\n/// Fails if not fangdang.";
    assert_eq!(doc(split), ["3: reject: rust_short_paragraph"]);
    assert!(doc("/// The old line that matches a line of the new text.\n///\n/// It is `None` for a line.").is_empty());
    let medium = "/// Starts the app with a window for each of `openings`.\n///\n/// Without openings, the app opens a window of no folder in their place.";
    assert!(doc(medium).is_empty());
    let chain = "/// The tree of every path.\n///\n/// It is `None` until it is laid out.\n///\n/// A filter keeps it.";
    assert_eq!(doc(chain), ["3: reject: rust_short_paragraph", "5: reject: rust_short_paragraph"]);
    assert!(
        doc("/// The tree of every path. It is `None` until it is laid out.\n///\n/// A filter keeps it.").is_empty()
    );
    let long = format!("/// The tree{}.\n///\n/// It is `None` until it is laid out.", " of every path".repeat(7));
    assert!(doc(&long).is_empty());
    assert!(doc("/// The tree.\n///\n/// # Panics\n///\n/// It panics.").is_empty());
    assert!(doc("/// The tree.\n///\n/// - It is short.").is_empty());
    assert!(doc("/// The tree is this:\n///\n/// It is short.").is_empty());
    assert!(doc("/// The tree.\n///\n/// It is one of these:\n///\n/// - A leaf.").is_empty());
    assert!(doc("/// The tree.\n///\n/// ```\n/// x\n/// ```\n///\n/// It is short.").is_empty());
}

#[test]
fn rust_rejects_the_docs_of_tests() {
    assert_eq!(shape("rust", "x.rs", "/// The test.\n#[test]\nfn f() {}\n"), ["1: reject: rust_no_test_docs"]);
    let attributed = "/// The test.\n#[tokio::test]\n#[ignore]\nasync fn f() {}\n";
    assert_eq!(shape("rust", "x.rs", attributed), ["1: reject: rust_no_test_docs"]);
    assert!(shape("rust", "x.rs", "/// Helps a test.\n#[cfg(test)]\nfn f() {}\n").is_empty());
    assert_eq!(shape("rust", "tests/x.rs", "//! A test module.\n"), ["1: reject: rust_no_test_module_docs"]);
    assert_eq!(shape("rust", "src/tests.rs", "//! A test module.\n"), ["1: reject: rust_no_test_module_docs"]);
    assert!(shape("rust", "src/x.rs", "//! A module.\n").is_empty());
}

/// What `rust` reports for the one doc `doc` of `item` as `rule: message`.
fn item_doc(doc: &str, item: &str) -> Vec<String> {
    let tree = Tree::new(&[("x.rs", &format!("/// {doc}\n{item}\n"))]);
    let out = tree.run(&["rust", "x.rs"]).stdout;
    out.lines().map(|l| l.splitn(4, ": ").skip(2).collect::<Vec<_>>().join(": ")).collect()
}

#[test]
fn rust_rejects_a_question_word_that_starts_the_doc_of_a_type() {
    let noun = "start with \"The\" or \"A/An\" and a noun phrase that describes its value, not one that only repeats \
                its name";
    let found = item_doc("What a parser reads.", "pub struct Parser;");
    assert_eq!(found, [format!("rust_struct_doc: the doc of a struct may not start with \"What\", so {noun}")]);
    assert!(item_doc("Where it goes.", "pub(crate) struct HTTPServer {}")[0].ends_with(noun));
    let found = item_doc("How a parse fails.", "enum ParseError {}");
    assert_eq!(
        found,
        ["rust_enum_doc: the doc of an enum may not start with \"How\", so start with \"Error returned …\""]
    );
    assert!(item_doc("Whether it is on.", "enum Order { A }")[0].ends_with(noun));
    let found = item_doc("What renders.", "pub trait HTTPRender {}");
    assert!(
        found[0].starts_with("rust_trait_doc: the doc of a trait may not start with \"What\", so start with \"Types")
    );
    assert!(found[0].ends_with("\"An HTTP render is …\" or \"An HTTP render represents …\""), "{found:?}");
    assert!(item_doc("A parser of rows.", "pub struct Parser;").is_empty());
    assert!(item_doc("What a parser reads.", "pub const PARSER: u8 = 1;").is_empty());
}

#[test]
fn rust_rejects_a_noun_phrase_of_of_that_starts_the_doc_of_a_function() {
    let verb = "start with a verb explaining what the function does, also considering anything not obvious from its signature. Do not use a filler verb before the same noun phrase";
    let found = item_doc("The rows of a table.", "pub fn rows(&self) -> Vec<Row> {");
    assert_eq!(found, [format!("rust_fn_doc: the doc of a function may not start with \"The … of …\", so {verb}")]);
    let found = item_doc(
        "The first sixty characters of `s`, quoted.",
        "    pub(crate) async fn head(\n        &self,\n    ) -> String\n    where\n        T: Ord,\n    {",
    );
    assert!(found[0].ends_with(verb), "{found:?}");
    assert!(item_doc("The text\n/// of a check.", "fn f() {}")[0].ends_with(verb));
    let found = item_doc("A check of emptiness.", "fn is_empty(&self) -> bool {");
    assert!(found[0].ends_with("so start with \"Whether …\" because it returns a bool"), "{found:?}");
    assert!(item_doc("A list of flags.", "fn rows(&self) -> Option<bool> {")[0].ends_with(verb));
    // A filler verb before the same noun phrase of "the" is rejected, but one before "a" or "an" is allowed.
    let found = item_doc("Finds the end of the run at `i`.", "fn end() {}");
    assert!(found[0].contains("may not start with \"Finds the … of …\""), "{found:?}");
    assert!(item_doc("Looks up the advice of a rule.", "fn advice() {}")[0].contains("\"Looks up the … of …\""));
    assert!(item_doc("Gives the name of the rule.", "fn name() {}")[0].contains("\"Gives the … of …\""));
    assert!(item_doc("Takes the text of a file.", "fn take() {}")[0].contains("\"Takes the … of …\""));
    let found = item_doc("Evaluates the score of a rule.", "fn score() {}");
    assert!(found[0].contains("\"Evaluates the … of …\""), "{found:?}");
    assert!(item_doc("Evaluates a rule against the text.", "fn check() {}").is_empty());
    for verb in ["Builds", "Locates", "Makes", "Names", "Reports"] {
        let found = item_doc(&format!("{verb} the end of the run."), "fn end() {}");
        assert!(found[0].contains(&format!("\"{verb} the … of …\"")), "{found:?}");
    }
    assert!(item_doc("Builds a check from the rules.", "fn new() {}").is_empty());
    assert!(item_doc("Gives a name to the rule.", "fn name() {}")[0].contains("may not start with \"Gives\""));
    assert!(item_doc("Takes in a token.", "fn next() {}")[0].contains("may not start with \"Takes\""));
    for verb in ["Tells", "Says", "Answers", "Asks"] {
        let found = item_doc(&format!("{verb} a question."), "fn next() {}");
        assert!(found[0].contains(&format!("may not start with \"{verb}\"")), "{found:?}");
    }
    // A bare verb is allowed where a word of the function's name starts with its stem.
    assert!(item_doc("Gives a name to the rule.", "fn give_name() {}").is_empty());
    assert!(item_doc("Takes in a token.", "fn take() {}").is_empty());
    assert!(item_doc("Tells the user why.", "fn tell_user() {}").is_empty());
    assert!(item_doc("Says hello.", "fn say_hello() {}").is_empty());
    assert!(item_doc("Answers a question.", "fn answered() {}").is_empty());
    assert!(item_doc("Asks the user.", "fn ask_user() {}").is_empty());
    assert!(item_doc("Asks the user.", "fn askUser() {}").is_empty());
    assert!(item_doc("Asks the queue.", "fn task() {}")[0].contains("may not start with \"Asks\""));
    assert!(item_doc("Returns a name of the file.", "fn name() {}").is_empty());
    assert!(item_doc("Appends the lines of `reports` to `out`.", "fn join() {}").is_empty());
    // The "of" belongs to the head noun only where at most three words come between it and the article.
    assert!(item_doc("A git work tree whose index tracks each `(path, text)` of `files`.", "fn new() {}").is_empty());
    assert!(item_doc("Each row of `t`, sorted.", "fn rows() {}").is_empty());
    assert!(item_doc("The root at `path`.", "fn at() {}").is_empty());
    assert!(item_doc("The rows, each of them sorted.", "fn rows() {}").is_empty());
    assert!(item_doc("The rows in `a.of`.", "fn rows() {}").is_empty());
    assert!(item_doc("Anything of note.", "fn rows() {}").is_empty());
}

#[test]
fn python_checks_the_summary_of_a_docstring_and_rejects_the_docs_of_tests() {
    assert!(shape("python", "x.py", "def f():\n    \"\"\"One. Two.\"\"\"\n").is_empty());
    let doc = "def f():\n    \"\"\"One. Two. Three.\"\"\"\n";
    assert_eq!(shape("python", "x.py", doc), ["2: reject: python_summary_sentence"]);
    let doc = "def f():\n    \"\"\"The rows of the table that a view reads, sorted by their name.\"\"\"\n";
    assert_eq!(shape("python", "x.py", doc), ["2: reject: python_summary_clauses"]);
    let doc = "def f():\n    \"\"\"The rows.\n\n    They are sorted.\n    \"\"\"\n";
    assert_eq!(shape("python", "x.py", doc), ["4: reject: python_short_paragraph"]);
    let doc = "def f(a, b):\n    \"\"\"The rows.\n\n    Parameters:\n        a: The rows.\n        b: The rows.\n    \"\"\"\n";
    assert!(shape("python", "x.py", doc).is_empty());
    let module = "\"\"\"A test module.\"\"\"\n";
    assert_eq!(shape("python", "tests/test_x.py", module), ["1: reject: python_no_test_module_docs"]);
    assert_eq!(shape("python", "pkg/test_x.py", module), ["1: reject: python_no_test_module_docs"]);
    assert!(shape("python", "pkg/x.py", module).is_empty());
    let tests = "class TestX:\n    \"\"\"The tests of X.\"\"\"\n\n    def test_y(self):\n        \"\"\"It works.\"\"\"\n\n\
                 async def test_z():\n    \"\"\"It works.\"\"\"\n\ndef testable():\n    \"\"\"It works.\"\"\"\n";
    assert_eq!(shape("python", "x.py", tests), ["5: reject: python_no_test_docs", "8: reject: python_no_test_docs"]);
}

#[test]
fn a_rule_whose_name_is_commented_out_is_off() {
    let tree = Tree::new(&[
        ("x.rs", "/// Checks it.\n#[test]\nfn f() {}\n"),
        ("y.py", "def test_y():\n    \"\"\"It.\"\"\"\n"),
    ]);
    let rules = tree.0.join("rules");
    std::fs::create_dir_all(&rules).unwrap();
    let rust = include_str!("rules/rust/rust.txt").replace("\nrust_no_test_docs", "\n# rust_no_test_docs");
    let python = include_str!("rules/python/python.txt").replace("\npython_no_test_docs", "\n# python_no_test_docs");
    std::fs::write(rules.join("rust.txt"), rust).unwrap();
    std::fs::write(rules.join("python.txt"), python).unwrap();
    assert_eq!(tree.run(&[rules.to_str().unwrap()]).stdout, "");
    assert!(tree.run(&["rust"]).stdout.starts_with("x.rs:1: reject: rust_no_test_docs:"));
    assert!(tree.run(&["python"]).stdout.starts_with("y.py:2: reject: python_no_test_docs:"));
}

#[test]
fn a_name_whose_of_marks_a_possessor_is_offered_a_rename_that_fits_its_shape() {
    let text = "impl Kind { pub fn of(token: &Token) -> Kind { Kind } }\n\
                impl Kind { pub fn of(a: u8, b: u8) -> Self { Kind } }\n\
                pub fn theme_of(doc: &Doc) -> u8 { 0 }\n\
                pub fn kind_of(arg: &str, path: &Path) -> Result<Kind, String> { todo!() }\n\
                impl Doc { pub fn unit_of(&self) -> u8 { 0 } }\n\
                pub fn tree_of_saves() {}\n\
                pub fn number_of_values() {}\n\
                pub fn rows_of_each() {}\n\
                impl Doc { pub fn of_atom(&self, x: u8) -> Self { Doc } }\n\
                impl Kind { fn of_file(name: &str) -> Option<Kind> { None } }\n\
                pub struct RequestOf<T>(T);\n\
                pub struct Holder { rows_of: u8, of_trait: bool }\n\
                fn f() { let name_of = 1; }\n\
                fn g(header_of_page: u8) {}\n\
                trait Make { fn of(x: u8) -> Self; }\n\
                pub fn of(doc: &Doc) -> u8 { 0 }\n\
                impl Kind { fn of_name(name: &str) -> Option<&'static Kind> { None } }\n";
    assert_eq!(
        possessive(text),
        [
            "1: `Kind::of` returns a `Kind` and could be `impl From<&Token> for Kind` or `from_token`",
            "2: `Kind::of` returns a `Kind` and could be a constructor such as `new`",
            "3: `theme_of` marks its possessor `doc` with \"of\" and could be `doc.theme()`",
            "4: `kind_of` returns a `Kind` and could be a constructor such as `Kind::from_…`",
            "5: `Doc::unit_of` marks its receiver with \"of\" and could be `unit`",
            "6: `tree_of_saves` puts its possessor after \"of\" and could be `save_tree`",
            "7: `number_of_values` counts with \"number of\" and could be `value_count`",
            "8: `rows_of_each` names a part \"of each\" and could be named for its contents",
            "9: `Doc::of_atom` returns a `Doc` and could be `with_atom`",
            "10: `Kind::of_file` returns a `Kind` and could be `from_file`",
            "11: `RequestOf<…>` repeats its parameter with \"Of\" and could be `Request<…>`",
            "12: the field `rows_of` marks a possessor with \"of\" and could be `rows`",
            "12: the field `of_trait` names only a relation and could be named for its contents",
            "13: the variable `name_of` marks a possessor with \"of\" and could be `name`",
            "14: `header_of_page` puts its possessor after \"of\" and could be `page_header`",
            "15: `Make::of` returns a `Self` and could be `from_u8`",
            "16: `of` names only a relation and could be a method of `Doc` named for its result",
            "17: `Kind::of_name` starts with \"of\" and could be named for its result",
        ]
    );
}

#[test]
fn a_name_whose_of_marks_a_type_an_operand_or_no_possessor_passes() {
    let text = "pub fn size_of<T>() -> usize { 0 }\n\
                pub fn type_name_of_val<T: ?Sized>(_val: &T) -> &'static str { \"\" }\n\
                impl TypeId { pub fn of<T: ?Sized + 'static>() -> TypeId { TypeId } }\n\
                impl Doc {\n\
                    pub fn is_prefix_of(&self, other: &Doc) -> bool { true }\n\
                    pub fn index_of(&self, id: &str) -> usize { 0 }\n\
                    pub fn class_of_record(&self, record: &Record) -> u8 { 0 }\n\
                    pub fn is_power_of_two(&self) -> bool { true }\n\
                    pub fn as_slice_of_cells(&self) -> &[u8] { &[] }\n\
                }\n\
                pub struct AsOf;\n\
                pub enum ErrorKind { OutOfMemory, EndOfFile, DayOfWeek }\n\
                pub const LARGEST_POWER_OF_TEN: u32 = 1;\n\
                struct EntryInOneOfTheLists;\n\
                pub fn close_folder_of(path: &Path) {}\n\
                enum Rule { RustPossessiveOf }\n\
                fn f() { let day_of_year = 3; }\n";
    assert!(possessive(text).is_empty());
}

#[test]
fn the_name_of_a_language_builtin_passes_only_in_full() {
    let text = "pub fn size_of(ty: &Type) -> usize { 0 }\n\
                pub fn sizeof(ty: &Type) -> usize { 0 }\n\
                pub fn align_of_val(value: &Value) -> usize { 0 }\n\
                pub fn type_of(expr: &Expr) -> Type { Type }\n\
                pub fn index_of(items: &[Item], id: &str) -> usize { 0 }\n\
                pub enum Builtin { SizeOf, AlignOf, OffsetOf, TypeOf, InstanceOf }\n\
                const SIZE_OF: usize = 1;\n\
                pub struct Heap { size_of: usize }\n";
    assert!(possessive(text).is_empty());
    assert_eq!(
        possessive("pub fn size_of_heap() -> usize { 0 }\n"),
        ["1: `size_of_heap` puts its possessor after \"of\" and could be `heap_size`"]
    );
}

#[test]
fn a_foreign_name_a_trait_impl_a_test_and_a_macro_are_not_checked() {
    let text = "#[repr(C)] pub struct Image { pub size_of_heap: u32 }\n\
                extern \"C\" { fn map_of(); }\n\
                pub struct Header { pub SizeOfImage: u32 }\n\
                #[unsafe(no_mangle)] fn kind_of(x: u8) {}\n\
                impl Make for Doc { fn of(x: u8) -> Self { Doc } }\n\
                #[test]\nfn the_kind_of_a_token_is_its_class() {}\n\
                macro_rules! offset_of { () => {} }\n\
                cases! { fn theme_of() {} }\n\
                // fn theme_of(doc: &Doc) {}\n\
                const NOTE: &str = \"fn theme_of(doc: &Doc) {}\";\n";
    assert!(possessive(text).is_empty());
}

#[test]
fn an_error_with_a_vague_name_is_offered_the_names_that_fit_its_type_and_binding() {
    let text = "fn f(why: &module::Error) {}\n\
                impl X { fn f<T: Into<u8>>(&self, mut why: Box<dyn Error + Send>) {} }\n\
                fn f(x: u8, why: PyException) {}\n\
                fn f() { let why: io::Error = g(); }\n\
                fn f() { let mut why: Box<dyn Iterator<Item = ParseErr>> = g(); }\n\
                fn f() { g(|why: &IOError| h(why)); g(move |x: u8, why: ExcInfo| 1); }\n\
                fn f() { let g = |&why: &T::Err| 1; }\n\
                trait T { fn f(\n    x: u8,\n    why: Error,\n); }\n\
                fn f(what: WhyError) { let what: Error = g(); }\n";
    assert_eq!(
        rust_messages("rust_error_words", text),
        [
            "1: the parameter `why` has the error type `&module::Error` and could be `err` or `error`",
            "2: the parameter `why` has the error type `Box<dyn Error+Send>` and could be `err` or `error`",
            "3: the parameter `why` has the error type `PyException` and could be `err`, `error`, `exc` or `exception`",
            "4: the variable `why` has the error type `io::Error` and could be `e`, `err` or `error`",
            "5: the variable `why` has the error type `Box<dyn Iterator<Item=ParseErr>>` and could be `e`, `err` or \
             `error`",
            "6: the closure parameter `why` has the error type `&IOError` and could be `e`, `err` or `error`",
            "6: the closure parameter `why` has the error type `ExcInfo` and could be `e`, `err`, `error`, `exc` or \
             `exception`",
            "7: the closure parameter `why` has the error type `&T::Err` and could be `e`, `err` or `error`",
            "10: the parameter `why` has the error type `Error` and could be `err` or `error`",
            "12: the parameter `what` has the error type `WhyError` and could be `err` or `error`",
            "12: the variable `what` has the error type `Error` and could be `e`, `err` or `error`",
        ]
    );
}

#[test]
fn a_vague_name_whose_type_is_no_error_or_is_not_written_passes() {
    let text = "fn f(why: &str, x: Error) {}\n\
                fn f(why: WhyError, what: &WhatErr, how: Error) {}\n\
                fn f(why: Exchange, why_not: Error) {}\n\
                struct S { why: Error }\n\
                fn f() { let s = S { a: |x| x, why: Error::new() }; }\n\
                fn f() { let why = Error::new(); let why: u8 = Error::code(); }\n\
                fn f() { match x { Err(why) => g(why), | A | B => h(a | b, Error) } }\n\
                // fn f(why: Error) {}\n\
                const NOTE: &str = \"fn f(why: Error) {}\";\n";
    assert!(rust_messages("rust_error_words", text).is_empty());
}

#[test]
fn a_rules_file_of_named_rules_rejects_a_name_that_it_does_not_know() {
    let tree = Tree::new(&[]);
    std::fs::write(tree.0.join("rust.txt"), "# A comment.\n\npython_summary_words\n").unwrap();
    let error = tree.try_run(&[tree.0.join("rust.txt").to_str().unwrap()]).err().unwrap();
    assert!(error.ends_with("rust.txt:3: python_summary_words is not a rule of this file, whose rules are:\n  \
                             rust_summary_sentence\n  rust_summary_words\n  rust_summary_clauses\n  rust_short_paragraph\n  rust_no_test_module_docs\n  rust_no_test_docs\n  \
                             rust_struct_doc\n  rust_enum_doc\n  rust_trait_doc\n  rust_fn_doc\n  \
                             rust_possessive_of\n  rust_error_words"));
}

#[test]
fn the_built_in_rules_file_of_each_language_lists_every_rule_of_it() {
    for ruleset in ["rust", "python"] {
        let (rules, _) = rules::resolve(ruleset).unwrap();
        let text = rules.rust.or(rules.python).unwrap();
        let file_rules: Vec<&str> =
            text.lines().map(|l| l.trim_start_matches("# ")).filter(|l| l.starts_with(ruleset)).collect();
        let tree = Tree::new(&[]);
        let file = tree.0.join(format!("{ruleset}.txt"));
        std::fs::write(&file, "unknown\n").unwrap();
        let error = tree.try_run(&[file.to_str().unwrap()]).err().unwrap();
        assert_eq!(file_rules, error.lines().skip(1).map(str::trim).collect::<Vec<_>>());
    }
}

#[test]
fn docs_finds_each_rule_by_pattern() {
    let cases = [
        ("It is no parser.", "no-negation"),
        ("A value that nothing reads.", "negative relative"),
        ("It is the file a request writes.", "object relative"),
        ("It is a name, as the user spells it.", "as clause"),
        ("It shows what is typed.", "vague what"),
        ("It joined a file of it.", "verbed of it"),
        ("It is beside the point.", "banned word"),
        ("The row's owner's map.", "possessive chain"),
        ("Whether `code` is one of `codes`, which are sorted.", "short which"),
        ("It is underlined only under the pointer, because its color does not change there.", "negative because"),
        ("Splits the lines, each with its indentation and its tokens.", "repeated its"),
        ("It returns its context where it is an identifier.", "vague it"),
        ("Formats the path, or as it is where it is outside the root.", "vague it"),
        ("It names the rule, which turns it on and labels it.", "it chain"),
    ];
    for (doc, rule) in cases {
        let found = docs("x.rs", &format!("/// {doc}\nfn f() {{}}\n"));
        assert!(found.contains(&format!("1: reject: {rule}")), "{doc}: {found:?}");
    }
    assert_eq!(docs("x.rs", "/// One.\n///\n/// The key: name of it.\nfn f() {}\n"), ["3: warn: colon fragment"]);
    assert_eq!(docs("x.rs", "/// It is made here.\nfn f() {}\n"), ["1: reject: banned word"]);
    assert!(docs("x.rs", "/// A made-up name.\nfn f() {}\n").is_empty());
    let apart = "/// Checks the docs of the file by its language, or reports nothing where its language has no docs.\n";
    assert!(docs("x.rs", &format!("{apart}fn f() {{}}\n")).is_empty());
    assert!(docs("x.rs", "/// Splits it into lines.\n///\n/// Each line keeps its number.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "/// The mean, which is only indicative.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "/// A join, which is not text.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "/// Copy them out because cache mounts do not persist.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "/// Whether the flag is required, because it is not optional.\nfn f() {}\n").is_empty());
}

#[test]
fn docs_prints_the_advice_of_a_rule_found_once() {
    let tree = Tree::new(&[("x.rs", "/// A `-o`, which is stable.\n///\n/// A `-p`, which is stable.\nfn f() {}\n")]);
    let out = tree.run(&["claude@5/docs.txt", tree.0.join("x.rs").to_str().unwrap()]);
    assert!(out.stderr.starts_with("Docs of claude@5 found:\n  short which: Put the fact on the noun"));
    assert_eq!(out.stderr.matches("short which").count(), 1);
    let tree = Tree::new(&[("x.rs", "/// A cap, because a disk does not need more.\nfn f() {}\n")]);
    let out = tree.run(&["claude@5/docs.txt", tree.0.join("x.rs").to_str().unwrap()]);
    assert!(out.stderr.contains("does not change\".\n    Reword a reason"));
    let tree = Tree::new(&[("x.rs", "/// The row's owner's map.\nfn f() {}\n")]);
    let out = tree.run(&["claude@5/docs.txt", tree.0.join("x.rs").to_str().unwrap()]);
    let general = include_str!("rules/claude@5/docs-advice.txt");
    assert_eq!(out.stderr, format!("Docs of claude@5 found:\n\n{general}"));
    let tree = Tree::new(&[("x.rs", "/// One.\nfn f() {}\n")]);
    assert!(tree.run(&["claude@5/docs.txt", tree.0.join("x.rs").to_str().unwrap()]).stderr.is_empty());
    let tree = Tree::new(&[("x.rs", "/// The rows of a table.\nfn f() {}\n")]);
    let out = tree.run(&["rust", "x.rs"]);
    assert_eq!(out.stderr, format!("Docs of rust found:\n\n{}", include_str!("rules/rust/rust-advice.txt")));
}

#[test]
fn docs_reads_markdown_without_code_tables_or_headings() {
    assert!(docs("x.md", "# What is it\n\n    what is code\n\n| what is |\n\n`what is` here.\n").is_empty());
}

#[test]
fn docs_checks_python_docstrings() {
    let wide = format!("def f():\n    \"\"\"{}.\"\"\"\n", "a".repeat(200));
    assert!(docs("pylib/python/x.py", &wide).is_empty());
    let test = "\"\"\"A test module.\"\"\"\n";
    assert!(docs("pylib/python/tests/test_x.py", test).is_empty());
    let class = "class C:\n    x: int\n    \"\"\"It is what is given.\"\"\"\n\n    def f(self):\n        \
                 '''One.\n\n        Parameters:\n            v: what is it.\n\n        References:\n            \
                 What is.\n        '''\n";
    assert_eq!(docs("pylib/python/x.py", class), ["3: reject: vague what", "9: reject: vague what"]);
}

#[test]
fn docs_lists_files_by_suffix_outside_excludes_and_skips_suffixes_that_match_nothing() {
    let bad = "/// It shows what is typed.\nfn f() {}\n";
    let tree = Tree::new(&[("a/x.rs", bad), ("vendor/y.rs", bad), ("notes.txt", "/// One. Two.\n")]);
    let out = tree.run(&["claude@5/docs.txt", "--ext", ".rs,.md,py", "--exclude=vendor"]);
    assert_eq!(out.stdout.lines().map(|l| l.split(':').next().unwrap()).collect::<Vec<_>>(), ["a/x.rs"]);
    assert!(out.failed);
}

#[test]
fn docs_lists_files_by_a_name_in_ext() {
    let bad = "# It shows what is typed.\nFROM x\n";
    let files = [
        ("Dockerfile", bad),
        ("deploy/Dockerfile.dev", bad),
        ("NotDockerfile", bad),
        ("a.rs", "/// It shows what is typed.\n"),
    ];
    let tree = Tree::new(&files);
    let out = tree.run(&["claude@5/docs.txt", "--ext", "Dockerfile"]);
    let paths: Vec<&str> = out.stdout.lines().map(|l| l.split(':').next().unwrap()).collect();
    assert_eq!(paths, ["Dockerfile", "deploy/Dockerfile.dev"]);
    let error = tree.try_run(&["claude@5/strings.txt", "--ext", "Dockerfile"]).err().unwrap();
    assert!(error.contains("cannot read Dockerfile"));
}

#[test]
fn each_kind_rejects_an_unknown_option_and_a_suffix_it_cannot_read() {
    let tree = Tree::new(&[]);
    let error = |args: &[&str]| tree.try_run(args).err().unwrap();
    for ruleset in ["claude@5", "claude@5/identifiers.txt", "claude@5/docs.txt", "claude@5/strings.txt"] {
        assert!(error(&[ruleset, "--all"]).starts_with("unknown option --all"));
    }
    assert!(error(&["claude@5/docs.txt", "--ext", ".ts"]).contains("cannot read .ts"));
    assert!(error(&["claude@5/identifiers.txt", "--ext=md"]).contains("cannot read .md"));
    assert!(error(&["claude@5/strings.txt", "--ext=md"]).contains("cannot read .md"));
    assert!(error(&["claude@5/docs.txt", "--forbid", "near"]).contains("only to identifiers"));
}

#[test]
fn the_first_argument_names_a_built_in_ruleset_or_a_path_and_may_pick_one_kind() {
    let tree = Tree::new(&[
        ("a/kept.rs", "/// It shows what is typed.\nfn f() {}\n"),
        ("notes.md", "It shows what is typed.\n"),
    ]);
    let lines = |out: Output| {
        out.stdout.lines().map(|l| l.splitn(4, ": ").take(2).collect::<Vec<_>>().join(": ")).collect::<Vec<_>>()
    };
    assert_eq!(lines(tree.run(&["claude@5", "a"])), ["a/kept.rs:1: kept in kept.rs", "a/kept.rs:1: reject"]);
    assert_eq!(lines(tree.run(&["claude@5/identifiers.txt", "a"])), ["a/kept.rs:1: kept in kept.rs"]);
    assert_eq!(lines(tree.run(&["claude@5/docs.txt", "a"])), ["a/kept.rs:1: reject"]);
    assert_eq!(lines(tree.run(&["claude@5/identifiers", "a"])), ["a/kept.rs:1: kept in kept.rs"]);
    assert_eq!(lines(tree.run(&["claude@5/docs", "a"])), ["a/kept.rs:1: reject"]);
    // A directory of rules, with only the rules of one kind and without advice.
    let rules = tree.0.join("rules/house");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(rules.join("identifiers.txt"), "kept  # a vague participle\n").unwrap();
    let out = tree.run(&[rules.to_str().unwrap(), "a", "notes.md"]);
    assert_eq!(out.stdout, "a/kept.rs:1: kept in kept.rs\n");
    assert!(out.stderr.contains("rules/house found:"));
    let out = tree.run(&[rules.join("identifiers").to_str().unwrap(), "a"]);
    assert_eq!(out.stdout, "a/kept.rs:1: kept in kept.rs\n");
    let docs = rules.join("docs.txt");
    assert!(tree.try_run(&[docs.to_str().unwrap()]).err().unwrap().contains("has no docs.txt"));
    let error = |args: &[&str]| tree.try_run(args).err().unwrap();
    assert!(error(&["claude@9"]).contains("is not a built-in ruleset or a path.\n\nBuilt-in rulesets:\n  claude@5"));
    let kinds = "a rules file is identifiers.txt, docs.txt, strings.txt, rust.txt or python.txt";
    assert!(error(&["claude@5/messages.txt"]).contains(kinds));
    assert!(error(&["claude@5/messages"]).contains(kinds));
    assert!(error(&["--ext", ".rs"]).starts_with("usage:"));
    let version = format!("prosecop {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(tree.run(&["-V"]).stdout, version);
    assert_eq!(tree.run(&["--version"]).stdout, version);
    assert!(error(&["-x"]).starts_with("usage:"));
    assert!(error(&["-V", "a"]).starts_with("usage:"));
}

#[test]
fn a_list_of_rulesets_reports_what_each_ruleset_reports_in_its_order() {
    let tree = Tree::new(&[
        ("a/kept.rs", "/// It shows what is typed.\nfn f() {}\n\n/// The size of a file.\nfn size() {}\n"),
        ("a/x.py", "def f():\n    \"\"\"It shows what is typed. It is short.\"\"\"\n"),
    ]);
    let joined = |rulesets: &[&str]| {
        let outputs: Vec<Output> = rulesets.iter().map(|r| tree.run(&[r, "a"])).collect();
        let stdout: String = outputs.iter().map(|o| o.stdout.as_str()).collect();
        let stderr: String = outputs.iter().map(|o| o.stderr.as_str()).collect();
        (stdout, stderr, outputs.iter().any(|o| o.failed))
    };
    for list in ["claude@5,rust,python", "python,claude@5/docs,rust", "claude@5/docs,claude@5/identifiers"] {
        let out = tree.run(&[list, "a"]);
        let rulesets: Vec<&str> = list.split(',').collect();
        assert_eq!((out.stdout, out.stderr, out.failed), joined(&rulesets), "{list}");
    }
    let out = tree.run(&["rust,python", "a", "--forbid", "size"]);
    assert!(out.stdout.starts_with("a/kept.rs:5: size in size\n"));
    assert_eq!(out.stdout.matches(" size in size").count(), 1);
    let error = |args: &[&str]| tree.try_run(args).err().unwrap();
    assert!(error(&["claude@5,rust,claude@5"]).contains("names the rules of claude@5 more than once"));
    assert!(error(&["claude@5,claude@5/docs"]).contains("names the rules of claude@5 more than once"));
    assert!(error(&["claude@5,,rust"]).contains("has an empty ruleset"));
    assert!(error(&["rust,claude@9"]).starts_with("claude@9 is not a built-in ruleset"));
    assert!(error(&["rust,python", "--ext", ".md"]).contains("rust,python cannot read .md"));
    assert!(error(&["claude@5/docs,rust/rust", "--forbid", "size"]).contains("only to identifiers"));
}

#[test]
fn docs_rules_report_an_error_with_its_line_or_rule() {
    let parse = |text: &str| crate::patterns::Rules::parse(text, "docs.txt").err().unwrap();
    assert_eq!(parse("verdict = reject\n"), "docs.txt:1: a field must follow a `[NAME]`");
    assert_eq!(parse("[a]\npattern = {verbs}\n"), "docs.txt:2: {verbs} is not defined");
    assert_eq!(parse("[a]\nverdict = maybe\n"), "docs.txt:2: unknown field or value: verdict = maybe");
    assert!(parse("[a]\npattern = (\n").starts_with("docs.txt: [a]: "));
    assert_eq!(parse("[a]\nverdict = warn\n"), "docs.txt: [a]: a rule needs a pattern");
    let words = "docs.txt:3: the words of a rule come from its pattern, so delete this line";
    assert_eq!(parse("[a]\npattern = x\nwords = x\n"), words);
}

#[test]
fn every_built_in_rule_searches_for_its_words_before_its_pattern() {
    let (claude, _) = rules::resolve("claude@5").unwrap();
    for text in [claude.docs.unwrap(), claude.strings.unwrap()] {
        let rules = crate::patterns::Rules::parse(&text, "rules.txt").unwrap();
        assert_eq!(rules.names_without_groups(), Vec::<&str>::new());
    }
}

#[test]
fn docs_finds_a_rule_across_the_lines_of_a_paragraph() {
    assert_eq!(
        docs("x.rs", "/// One.\n///\n/// It shows what\n/// is typed by hand.\nfn f() {}\n"),
        ["3: reject: vague what"]
    );
    let second = "/// One.\n///\n/// The first line\n/// it shows what is typed by hand.\nfn f() {}\n";
    assert_eq!(docs("x.rs", second), ["4: reject: vague what"]);
    assert_eq!(docs("x.md", "One line.\nIt shows what\nis typed by hand.\n"), ["2: reject: vague what"]);
    let python = "def f():\n    \"\"\"One.\n\n    It shows what\n    is typed by hand.\n    \"\"\"\n";
    assert_eq!(docs("x.py", python), ["4: reject: vague what"]);
    assert_eq!(docs("Cargo.toml", "# It shows what\n# is typed by hand.\na = 1\n"), ["1: reject: vague what"]);
}

#[test]
fn docs_keeps_paragraphs_list_items_code_and_quotes_apart() {
    assert!(docs("x.md", "It shows what\n\nis typed by hand.\n").is_empty());
    assert!(docs("x.md", "- It shows what\n- is typed by hand.\n").is_empty());
    assert!(docs("x.md", "It shows `what\nis` typed by hand.\n").is_empty());
    assert!(docs("x.md", "It shows \"what\nis\" typed by hand.\n").is_empty());
    let after = "/// One.\n///\n/// It shows `what\n/// is` typed, and what is\n/// shown to the user.\nfn f() {}\n";
    assert_eq!(docs("x.rs", after), ["4: reject: vague what"]);
    let words = "/// One.\n///\n/// It".to_string() + &" reads".repeat(28) + " (`a\n/// b`).\nfn f() {}\n";
    assert_eq!(docs("x.rs", &words), ["4: reject: short tail"]);
}

#[test]
fn docs_finds_a_short_last_line_and_a_short_word_that_ends_a_line_of_a_wrapped_paragraph() {
    let message = |path: &str, text: &str| {
        let tree = Tree::new(&[(path, text)]);
        let out = tree.run(&["claude@5/docs.txt", tree.0.join(path).to_str().unwrap()]).stdout;
        out.lines().map(|l| l.split_once(": reject: ").unwrap().1.to_string()).collect::<Vec<_>>()
    };
    let two = "/// Its orientation is changed by ImageIO, which leaves the pixels as\n/// they are.\nfn f() {}\n";
    assert_eq!(message("x.rs", two), ["short tail: Shorten the previous line so that it fits cleanly on one line."]);
    let three = "The size in pixels as the app shows, turned, then a count of frames and\nits size on disk, which the \
                 status line\nshows.\n";
    assert_eq!(
        message("x.md", three),
        ["short tail: Shorten this paragraph so that it fits cleanly on one fewer lines."]
    );
    let and = "//! An editor's rules for whole lines: the keys that break, indent, dedent and comment them, and\n//! \
               the sides of a conflict that a merge marked.\n";
    assert_eq!(message("x.rs", and), ["dangling word: Move this \"and\" to the beginning of the next line."]);
    for word in ["but", "or", "nor", "so", "a", "the", "on", "such", "then", "This; it", "Then. It"] {
        let text = format!(
            "def f():\n    \"\"\"One.\n\n    It reads the whole file from the disk, {word}\n    writes the file.\n    \"\"\"\n"
        );
        assert_eq!(docs("x.py", &text), ["4: reject: dangling word"]);
    }
    assert_eq!(
        docs("Cargo.toml", "# The tool reads the file, so\n# it writes the file.\na = 1\n"),
        ["1: reject: dangling word"]
    );
    let narrow = format!("{}\na short tail.\n", "The file is read, and then ".repeat(3));
    assert!(docs("x.md", &narrow).is_empty());
    let wide = format!("{}\na short tail.\n", "The file is read, and then ".repeat(4));
    assert_eq!(docs("x.md", &wide), ["2: reject: short tail"]);
}

#[test]
fn docs_keeps_a_short_line_that_is_not_the_tail_of_a_wrapped_sentence() {
    for text in [
        "It reads the file.\n\nIt writes.\n",
        "It reads the file and then\nwrites the rest of the file.\n",
        "It reads the file.\nIt writes.\n",
        "It reads these:\nthe file.\n",
        "It reads the file, and the rest.\n",
        "Heading\n=======\n",
        "<table>\n<tr>\n</table>\n",
        "[a]: https://example.com/a\n[b]: x\n",
        ">>> f(\"a long call that is checked\")\nTrue\n",
        "It holds a list of cases:\n(1) the first one, or\n(2) the second one.\n",
        "1. a\n   b c d e f g h i j k l m n o p.\n",
        "It reads the file, and\nwrites the file back to the disk where\nthe file came from.\n",
        "It reads the file, and\nwrites the file back.\n",
        "It reads the file, then the rest of the file, and the rest, files\nthat are read twice over.\n",
        "It reads the file, and the rest of the file, and the rest, 10\nfiles that are read twice.\n",
    ] {
        assert!(docs("x.md", text).is_empty(), "{text}");
    }
    assert!(docs("Cargo.toml", "a = 1  # It reads the whole file\nb = 2  # once.\n").is_empty());
    assert!(docs("x.rs", "/// One.\n///\n/// # Errors\n/// Never.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "/// One.\n///\n///     It reads the file and\n///     then.\nfn f() {}\n").is_empty());
    assert!(docs("x.rs", "fn f() {\n    // It reads the file and\n    // then.\n}\n").is_empty());
}

#[test]
fn docs_matches_any_whitespace_and_a_letter_outside_ascii_that_folds_to_ascii() {
    assert_eq!(docs("x.rs", "/// It shows what\u{a0}is\ttyped.\nfn f() {}\n"), ["1: reject: vague what"]);
    assert_eq!(docs("x.rs", "/// It is be\u{17f}ide the point.\nfn f() {}\n"), ["1: reject: banned word"]);
    let kelvin = "/// A value that nothing \u{212a}nows.\nfn f() {}\n";
    assert_eq!(docs("x.rs", kelvin), ["1: reject: negative relative"]);
}

#[test]
fn docs_reads_plain_text_as_prose() {
    assert_eq!(docs("x.txt", "word  # It shows what is typed.\n"), ["1: reject: vague what"]);
}

/// The disclaimer of the MIT license after a sentence that `claude@5/docs.txt` rejects.
const LICENSE: &str = "It shows what is typed.\n\nTHE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND.\n";

#[test]
fn a_license_file_is_skipped_by_its_name_and_text() {
    for path in
        ["LICENSE.md", "license.txt", "LICENSE-2.0.txt", "sub/LICENSE-MIT.md", "MIT-LICENSE.txt", "THEIR_MIT.md"]
    {
        assert!(docs(path, LICENSE).is_empty(), "{path}");
        assert_eq!(docs(path, "It shows what is typed.\n"), ["1: reject: vague what"], "{path}");
    }
    assert_eq!(docs("notes.md", LICENSE), ["1: reject: vague what"]);
    let code = format!("/// It shows what is typed.\nfn f() {{}}\n/* {LICENSE} */\n");
    for path in ["license.rs", "mit.rs"] {
        assert_eq!(docs(path, &code), ["1: reject: vague what"], "{path}");
    }
}

#[test]
fn a_license_file_much_longer_than_its_license_is_checked() {
    let long = format!("{LICENSE}\n{}", "word ".repeat(1000));
    assert!(docs("LICENSE.md", &long).contains(&"1: reject: vague what".to_string()));
}

#[test]
fn a_font_license_may_be_longer_than_the_mit_license() {
    let text = |words| {
        let conditions = "word ".repeat(words);
        format!(
            "It shows what is typed.\n\n{conditions}\n\nTHE FONT SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY\n"
        )
    };
    assert!(docs("Inter-LICENSE.txt", &text(900)).is_empty());
    assert!(docs("Inter-LICENSE.txt", &text(1300)).contains(&"1: reject: vague what".to_string()));
}

#[test]
fn the_text_of_each_common_license_is_recognized() {
    assert!(crate::license::is_text(include_str!("../LICENSE-MIT")));
    assert!(crate::license::is_text(include_str!("../LICENSE-APACHE")));
    for text in [
        "THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS\n\"AS IS\" AND ANY EXPRESS",
        "This software is provided 'as-is', without any express or implied warranty.",
        "Covered Software is provided under this License on an \"as is\" basis",
        "PROVIDE THE PROGRAM \"AS IS\" WITHOUT WARRANTY",
        "THE DATA FILES AND SOFTWARE ARE PROVIDED \"AS IS\", WITHOUT WARRANTY",
        "Affirmer offers the Work as-is and makes no representations",
    ] {
        assert!(crate::license::is_text(text), "{text}");
    }
}

/// The paragraphs of the headers of common licenses.
const HEADERS: &[&str] = &[
    include_str!("../LICENSE-MIT"),
    "Copyright 2024 Example Authors\n\nLicensed under the Apache License, Version 2.0 (the \"License\");\nyou may not use \
     this file except in compliance with the License.\nYou may obtain a copy of the License at\n\n    \
     http://www.apache.org/licenses/LICENSE-2.0\n\nUnless required by applicable law or agreed to in writing, \
     software\ndistributed under the License is distributed on an \"AS IS\" BASIS,\nWITHOUT WARRANTIES OR CONDITIONS \
     OF ANY KIND, either express or implied.\nSee the License for the specific language governing permissions \
     and\nlimitations under the License.\n",
    "This file is part of Example.\n\nThis program is free software: you can redistribute it and/or modify\nit under \
     the terms of the GNU General Public License as published by\nthe Free Software Foundation, either version 3 of \
     the License, or\n(at your option) any later version.\n\nThis program is distributed in the hope that it will be \
     useful,\nbut WITHOUT ANY WARRANTY; without even the implied warranty of\nMERCHANTABILITY or FITNESS FOR A \
     PARTICULAR PURPOSE.  See the\nGNU General Public License for more details.\n\nYou should have received a copy of \
     the GNU General Public License\nalong with this program.  If not, see <https://www.gnu.org/licenses/>.\n",
    "This Source Code Form is subject to the terms of the Mozilla Public\nLicense, v. 2.0. If a copy of the MPL was \
     not distributed with this\nfile, You can obtain one at http://mozilla.org/MPL/2.0/.\n",
    "Copyright (c) 2019-2024, Example, Inc. and its affiliates. All rights reserved.\nUse of this source code is \
     governed by a BSD-style license that can be\nfound in the LICENSE file.\n",
    "Copyright 2014 The Rust Project Developers. See the COPYRIGHT\nfile at the top-level directory of this \
     distribution and at\nhttp://rust-lang.org/COPYRIGHT.\n\nLicensed under the Apache License, Version 2.0 \
     <LICENSE-APACHE or\nhttp://www.apache.org/licenses/LICENSE-2.0> or the MIT license\n<LICENSE-MIT or \
     http://opensource.org/licenses/MIT>, at your\noption. This file may not be copied, modified, or \
     distributed\nexcept according to those terms.\n",
    "SPDX-FileCopyrightText: 2024 Jane Doe <jane@example.com>\nSPDX-License-Identifier: MIT OR Apache-2.0\n",
];

/// Writes `doc` at the top of a file of each language, and lists the files by name and text.
fn headed(doc: &str) -> [(&'static str, String); 3] {
    let prefixed = |prefix: &str| doc.lines().map(|l| format!("{prefix}{l}\n")).collect::<String>();
    [
        ("x.rs", format!("{}\nfn f() {{}}\n", prefixed("//! "))),
        ("x.py", format!("# A comment.\n\"\"\"{doc}\"\"\"\n\nx = 1\n")),
        ("x.toml", format!("{}\nx = 1\n", prefixed("# "))),
    ]
}

#[test]
fn a_license_header_is_not_checked_but_the_prose_after_it_is() {
    for header in HEADERS {
        for (path, text) in headed(header) {
            let out = Tree::new(&[(path, &text)]).run(&["claude@5,rust,python"]);
            assert_eq!(out.stdout, "", "{path}: {header}");
        }
        for (path, text) in headed(&format!("{header}\nIt shows what is typed.\n")) {
            let line = header.lines().count() + 2 + usize::from(path == "x.py");
            assert_eq!(docs(path, &text), [format!("{line}: reject: vague what")], "{path}: {header}");
        }
    }
}

#[test]
fn a_paragraph_with_other_prose_is_not_a_license_header() {
    for (doc, line) in [
        ("Copyright 2024 Example\nIt shows what is typed.\n", 2),
        ("Copyright 2024 Example. It shows what is typed.\n", 1),
        ("Copyright 2024 Example Inc. It shows what is typed.\n", 1),
        ("Licensed under the MIT license. It shows what is typed.\n", 1),
        ("This file is part of Example. It shows what is typed.\n", 1),
        ("It shows what is typed under the MIT license.\n\nCopyright 2024 Example\n", 1),
        ("Copyright 2024 Example\n\nIt shows what is typed.\n\nAll rights reserved.\n", 3),
    ] {
        for (path, text) in headed(doc) {
            let line = line + usize::from(path == "x.py");
            assert_eq!(docs(path, &text), [format!("{line}: reject: vague what")], "{path}: {doc}");
        }
    }
}

#[test]
fn the_paragraph_after_a_license_header_is_the_summary() {
    let doc = "Copyright 2024 Example\n\nOne is here. Two is here. Three is here.\n";
    let [(_, rust), (_, python), _] = headed(doc);
    assert_eq!(shape("rust", "x.rs", &rust), ["3: reject: rust_summary_sentence"]);
    assert_eq!(shape("python", "x.py", &python), ["4: reject: python_summary_sentence"]);
}

#[test]
fn a_license_header_may_follow_a_shebang_or_the_directives_of_a_dockerfile() {
    let header = HEADERS[2].lines().map(|l| format!("# {l}\n")).collect::<String>();
    let bad = "\n# It shows what is typed.\n";
    let line = header.lines().count() + 3;
    for (path, first) in [("Dockerfile", "# syntax=docker/dockerfile:1\n"), ("Makefile", "#!/usr/bin/make -f\n")] {
        assert_eq!(docs(path, &format!("{first}{header}{bad}")), [format!("{line}: reject: vague what")], "{path}");
    }
}

#[test]
fn code_skips_a_license_file_in_a_directory_with_a_forbidden_word() {
    for path in ["kept/LICENSE", "kept/LICENSE.rst", "kept/LICENSE.MIT"] {
        assert!(code(path, LICENSE).is_empty(), "{path}");
        assert_eq!(code(path, "").len(), 1, "{path}");
    }
}

#[test]
fn a_minified_file_is_skipped_by_its_name() {
    for path in ["kept.min.js", "kept-min.js", "kept.min.mjs", "kept.min.css", "kept.min.js.map"] {
        assert!(code(path, "let kept = 1;\n").is_empty(), "{path}");
    }
    for path in ["kept.js", "kept.min.rs", "kept_admin.js"] {
        assert!(!code(path, "let kept = 1;\n").is_empty(), "{path}");
    }
}

#[test]
fn a_minified_file_is_skipped_by_its_text() {
    let packed = "function f(kept){return kept+1};".repeat(100);
    assert!(code("bundle.js", &packed).is_empty());
    assert!(code("bundle.js", &format!("/*!\n * Bundle 1.0\n */\n{packed}\n//# sourceMappingURL=x\n")).is_empty());
    // The same code on lines of its own is not minified.
    assert!(!code("bundle.js", &packed.replace(';', ";\n")).is_empty());
    assert!(!code("bundle.js", "function f(kept){return kept+1};").is_empty());
}

#[test]
fn a_script_with_a_long_literal_is_not_minified() {
    let data = "QUJD".repeat(1000);
    assert_eq!(code("icon.js", &format!("const kept = 'data:image/png;base64,{data}';\n")).len(), 1);
}

#[test]
fn docs_checks_the_comments_of_makefiles() {
    let make = "# It shows what is typed.\nX := what  # It shows what is typed.\n\nall:\n\techo what # what is\n\t# It shows what is typed.\n";
    for path in ["Makefile", "makefile", "GNUmakefile", "sub/rules.mk"] {
        assert_eq!(docs(path, make), ["1: reject: vague what", "2: reject: vague what", "6: reject: vague what"]);
    }
    assert!(docs("Makefile", "X := what is\nall:\n\techo 'what is'\n").is_empty());
}

#[test]
fn docs_checks_the_comments_of_dockerfiles_but_not_their_directives() {
    let docker =
        "# syntax=docker/dockerfile:1\n# escape=`\n## It shows what is typed.\nFROM what\nRUN echo what # what is\n";
    for path in ["Dockerfile", "Dockerfile.dev", "Containerfile", "app.dockerfile"] {
        assert_eq!(docs(path, docker), ["3: reject: vague what"]);
    }
    assert_eq!(docs("Dockerfile", "FROM x\n# check=what is typed\n"), ["2: reject: vague what"]);
}

#[test]
fn docs_checks_the_comments_of_toml_outside_strings() {
    let toml = r##"# It shows what is typed.
a = "what is # what is" # It shows what is typed.
b = 'x\' # what is
c = """
# what is
""" # what is
d = '''what is # what'''
e = "\"#"
f = "a\\" # what is
"##;
    let found = docs("Cargo.toml", toml);
    assert_eq!(
        found,
        [
            "1: reject: vague what",
            "2: reject: vague what",
            "3: reject: vague what",
            "6: reject: vague what",
            "9: reject: vague what"
        ]
    );
}

#[test]
fn code_and_strings_skip_makefiles_dockerfiles_and_toml() {
    assert!(code("desk/Makefile", "kept:\n\techo \"kept\"\n").is_empty());
    assert!(code("desk/Dockerfile", "FROM kept\n").is_empty());
    assert!(code("desk/x.toml", "kept = 1\n").is_empty());
    assert!(strings("Makefile", "all:\n\techo \"It shows what is typed.\"\n").is_empty());
}

#[test]
fn code_checks_untracked_files_outside_gitignore() {
    let tree = Tree::new(&[(".gitignore", "ignored/\n"), ("a.rs", "")]);
    for path in ["untracked/kept.rs", "ignored/kept.rs"] {
        std::fs::create_dir_all(tree.0.join(path).parent().unwrap()).unwrap();
        std::fs::write(tree.0.join(path), "").unwrap();
    }
    assert_eq!(tree.code(&[]).stdout, "untracked/kept.rs:1: kept in kept.rs\n");
}

#[test]
fn code_runs_from_a_subdirectory_with_the_gitignore_above_it() {
    let tree = Tree::new(&[(".gitignore", "ignored/\n"), ("sub/kept.rs", ""), ("sub/ignored/kept.rs", "")]);
    assert_eq!(tree.code_in(&tree.0.join("sub"), &[]).stdout, "kept.rs:1: kept in kept.rs\n");
}

#[test]
fn code_runs_outside_a_git_work_tree_without_its_gitignore() {
    let tree = Tree::plain(&[(".gitignore", "ignored/\n"), ("ignored/kept.rs", "")]);
    assert_eq!(tree.code(&[]).stdout, "ignored/kept.rs:1: kept in kept.rs\n");
}

#[test]
fn code_skips_a_cache_directory_unless_a_path_names_it_or_is_inside_it() {
    let tag = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag.\n";
    let tree = Tree::plain(&[
        ("src/target/kept.rs", ""),
        ("target/CACHEDIR.TAG", tag),
        ("target/debug/kept.rs", ""),
        ("unsigned/CACHEDIR.TAG", "Signature: 0\n"),
        ("unsigned/kept.rs", ""),
    ]);
    let expected = "src/target/kept.rs:1: kept in kept.rs\nunsigned/kept.rs:1: kept in kept.rs\n";
    assert_eq!(tree.code(&[]).stdout, expected);
    for path in ["target", "target/debug", "target/debug/kept.rs"] {
        assert_eq!(tree.code(&[path]).stdout, "target/debug/kept.rs:1: kept in kept.rs\n");
    }
}

#[test]
fn code_reports_a_path_outside_the_root_as_it_was_named() {
    let tree = Tree::plain(&[("a/kept.rs", ""), ("b/x.rs", "")]);
    let b = tree.0.join("b");
    assert_eq!(tree.code_in(&b, &["../a"]).stdout, "../a/kept.rs:1: kept in kept.rs\n");
    let a = tree.0.join("a");
    let absolute = format!("{}/kept.rs:1: kept in kept.rs\n", a.display()).replace('\\', "/");
    assert_eq!(tree.code_in(&b, &[a.to_str().unwrap()]).stdout, absolute);
    assert_eq!(tree.code_in(&b, &[a.join("kept.rs").to_str().unwrap()]).stdout, absolute);
}

#[test]
fn code_takes_more_forbidden_words_and_allowed_words_or_compounds() {
    let text = "fn kept_near() {}\nfn made_least() {}\nfn held_kib() {}\nfn owed() {}\nfn owed_total() {}\n";
    let tree = Tree::new(&[("desk/a.rs", text)]);
    let out = tree.code(&["--forbid", "near,least,=owed", "--allow=kept,least", "--allow", "held_kib"]);
    let expected = "desk/a.rs:1: near in kept_near\ndesk/a.rs:2: made in made_least\ndesk/a.rs:4: owed in owed\n";
    assert_eq!(out.stdout, expected);
    assert!(out.stderr.contains("near: The word is forbidden by --forbid."));
}

#[test]
fn strings_finds_each_rule_in_a_message_and_stays_silent_on_a_sound_one() {
    let cases = [
        ("U+{c}, which a click copies", &["which subject", "narrated input"][..]),
        ("the lists must all have one length, which `{text}` might not", &["which subject"]),
        ("a `skip` may not name `{arch}`, which pycc does not compile for", &["which subject"]),
        ("`{n}` is a list, which may not be called", &["restated which"]),
        ("a `with` block runs as a function, which no `return` may leave", &["which subject"]),
        ("the binary crate, which nothing depends on, and builds", &["which subject", "interrupting which"]),
        ("{arg} is neither a ruleset, which are {}, nor a path", &["interrupting which"]),
        ("2**63 is no int64", &["noun negation"]),
        ("`object.__init__` sets no field", &["noun negation"]),
        ("There is no name here to rename", &["noun negation", "pronoun opener"]),
        ("`{program}` wrote what is not text: {e}", &["vague what"]),
        ("It is over {} MB", &["pronoun opener"]),
        ("It ended before the save was done", &["pronoun opener"]),
        ("the save stopped. It failed on the second step", &["pronoun opener"]),
        ("It's locked by another process", &["pronoun opener"]),
        ("Could not save {}\\nIt seems to be locked", &["pronoun opener"]),
        ("There remain three steps to run", &["pronoun opener"]),
        ("There, the cursor stops at the end", &[]),
        ("It Works is the name of the page", &[]),
        ("the file was saved successfully", &["filler"]),
        ("Something went wrong with the file", &["empty failure"]),
        ("a dict's key is a string literal", &["generic statement"]),
        ("an alias's type parameter takes a default, not a bound", &["generic statement"]),
        ("a parameter's name is interned", &["generic statement"]),
        ("an answer's arrays are in memory", &["generic statement"]),
        ("the value is set. Each row's value has its own type", &["generic statement"]),
        ("`x` is a list, not an `np.ndarray`", &[]),
        ("`{short}` takes a 1D array of at least 1 element", &[]),
        ("takes {x}, but a list's index is an int", &["generic statement"]),
        ("takes {x}, not a list's index", &[]),
        ("index {k} is past the end of {name}, which has {n} items", &[]),
        ("`{c}` is a frozen dataclass, which raises `FrozenInstanceError`", &[]),
        ("`{n}` may declare only its keys, since it is a `TypedDict`", &[]),
        ("cannot open it because it is locked", &["vague it"]),
        ("it failed because its file moved before it was read", &["vague it", "it chain"]),
        ("`{path}` keeps its mode, and its owner", &[]),
        ("What is the name of the file?", &[]),
        ("Could not show `{path}`: unreadable font", &[]),
    ];
    for (message, rules) in cases {
        let found = strings("x.rs", &format!("fn f() {{ g(\"{message}\"); }}\n"));
        let expected: Vec<String> = rules.iter().map(|rule| format!("1: {rule}")).collect();
        assert_eq!(found, expected, "{message}");
    }
}

#[test]
fn strings_checks_only_literals_shaped_like_sentences_outside_tests() {
    let rust = "fn f() {\n    g(\"It is\");\n    g(\"It_is_not_here\");\n    g(\"red green blue\");\n    \
                g(\"x = It is not here\");\n    g(\"It is not here\");\n}\n#[cfg(test)]\nmod tests {\n    \
                fn t() { g(\"It is not here\"); }\n}\n";
    assert_eq!(strings("src/x.rs", rust), ["6: pronoun opener"]);
    assert!(strings("src/tests.rs", rust).is_empty());
    assert!(strings("src/x.test.ts", "g('It is not here');\n").is_empty());
    assert_eq!(strings("src/x.ts", "g(`It is not ${here} now`);\n"), ["1: pronoun opener"]);
}

#[test]
fn strings_ends_a_test_at_its_closing_brace_outside_strings_and_comments() {
    let rust =
        "#[test]\nfn t() {\n    g(\"{\");\n    // {\n    g('{');\n}\n\nfn f() {\n    g(\"It is not here\");\n}\n";
    assert_eq!(strings("src/x.rs", rust), ["9: pronoun opener"]);
}

#[test]
fn strings_skips_python_docstrings_but_reads_a_message_on_a_line_of_its_own() {
    let python = "\"\"\"It is a module.\"\"\"\n\nLIMIT = 3\n\"\"\"It is the limit of the run.\"\"\"\n\n\
                  def f():\n    \"\"\"It is a function.\"\"\"\n    raise ValueError(\n        \
                  \"It is over the limit of %d\" % LIMIT\n    )\n";
    assert_eq!(strings("x.py", python), ["9: pronoun opener"]);
}

#[test]
fn strings_finds_a_rule_across_the_lines_of_a_literal_but_not_across_paragraphs() {
    let rust = "fn f() {\n    g(\"the parser wrote what\n      is not text\");\n}\n";
    assert_eq!(strings("x.rs", rust), ["2: vague what"]);
    assert_eq!(strings("x.rs", "fn f() { g(\"the parser wrote what\\nis not text\"); }\n"), ["1: vague what"]);
    let python =
        "def f():\n    raise ValueError(\n        \"\"\"the parser wrote what\n        is not text\"\"\"\n    )\n";
    assert_eq!(strings("x.py", python), ["3: vague what"]);
    assert!(strings("x.rs", "fn f() { g(\"the parser wrote what\\n\\nis not text\"); }\n").is_empty());
    let sentences = "fn f() { g(\"Entity despawned: {e}\\nNote that the entity is gone\"); }\n";
    assert_eq!(strings("x.rs", sentences), ["1: filler"]);
}

#[test]
fn strings_prints_the_advice_of_each_rule_found_and_the_strings_advice() {
    let tree = Tree::new(&[("x.rs", "fn f() { g(\"It is not here\"); }\n")]);
    let out = tree.run(&["claude@5/strings"]);
    assert!(out.failed && out.stderr.starts_with("Strings of claude@5 found:\n  pronoun opener: Start with"));
    assert!(out.stderr.contains("Consider who will read a message"), "{}", out.stderr);
}

/// Lists the context of each identifier of `text` with `told`, `held`, `kept` or `given` as `name=Context`.
/// An identifier without a context is listed as `name=-`.
fn contexts(path: &str, text: &str) -> Vec<String> {
    let lang = crate::lex::Lang::from_name(path).unwrap();
    let mut contexts = crate::context::Contexts::new(text, lang);
    let mut found = Vec::new();
    crate::lex::tokens(text, lang, |token| {
        let context = contexts.next(&token);
        if let crate::lex::Token::Ident(start, end) = token
            && ["told", "held", "kept", "given"].iter().any(|w| text[start..end].to_lowercase().contains(w))
        {
            found.push(format!("{}={}", &text[start..end], context.map_or("-".into(), |c| format!("{c:?}"))));
        }
    });
    found
}

#[test]
fn code_finds_the_context_of_each_identifier_in_rust() {
    let text = "use std::held;\nstruct Held { pub kept: u8, f: fn(u8) -> u8 }\nenum E { Told, Given { kept: u8 } }\n\
                impl X {\n    fn held(&self, given: u8) -> Kept {\n        let told = self.kept + Self::held();\n\
                        let x = X { kept: 1, told };\n        held(told)\n    }\n}\nconst HELD: u8 = 1;\n";
    let expected = [
        "held=-",
        "Held=Type",
        "kept=Field",
        "Told=Other",
        "Given=Other",
        "kept=Field",
        "held=Function",
        "given=Local",
        "Kept=-",
        "told=Local",
        "kept=-",
        "held=-",
        "kept=-",
        "told=Local",
        "held=Function",
        "told=Local",
        "HELD=Other",
    ];
    assert_eq!(contexts("a.rs", text), expected);
}

#[test]
fn code_finds_the_context_of_each_identifier_in_python() {
    let text = [
        "import held",
        "class Held(Base):",
        "    kept = 1",
        "    given: int",
        "",
        "    def told(self, given):",
        "        self.held = [given,",
        "    1]",
        "        self.kept: int = self.told()",
        "",
        "    @property",
        "    def kept_count(self): return 1",
        "    told_count = 2",
        "held = 2",
    ];
    let text = text.join("\n");
    let expected = [
        "held=Other",
        "Held=Type",
        "kept=Field",
        "given=Field",
        "told=Function",
        "given=Local",
        "held=Field",
        "given=Local",
        "kept=Field",
        "told=-",
        "kept_count=Function",
        "told_count=Field",
        "held=Other",
    ];
    assert_eq!(contexts("a.py", &text), expected);
}

#[test]
fn code_skips_the_names_of_keyword_arguments_in_python_but_not_of_parameters() {
    let found = |text: &str| contexts("a.py", text);
    assert_eq!(found("q = Quote(1, held=2)\n"), ["held=-"]);
    assert_eq!(found("class A(Base, held=2):\n    q = Quote(kept=2)\n"), ["held=-", "kept=-"]);
    assert_eq!(found("def f():\n    g(\n        # A comment.\n        held=2,\n    )\n"), ["held=-"]);
    // The value of an argument is still a use of a local.
    assert_eq!(found("def f():\n    g(held=kept)\n"), ["held=-", "kept=Local"]);
    assert_eq!(found("def f():\n    g(held == 1)\n"), ["held=Local"]);
    // A default declares its parameter, but a call inside a default does not.
    assert_eq!(found("def f(a=(1, 2), held=3): return g(kept=2)\n"), ["held=Local", "kept=-"]);
    assert_eq!(found("def f[T](a=g(held=2), kept=3):\n    pass\n"), ["held=-", "kept=Local"]);
    assert_eq!(found("def f():\n    g(lambda a, held=1: a, kept=2)\n"), ["held=Local", "kept=-"]);
    assert_eq!(found("def f():\n    g(lambda a={1: 2}, held=1: h(told=1))\n"), ["held=Local", "told=-"]);
}

#[test]
fn code_finds_the_context_of_each_identifier_in_a_script() {
    let text = "class Held extends Base {\n  kept = 1;\n  private given: number;\n  #told;\n\
                  told(given: string) { this.held = given; return this.kept; }\n}\n\
                function held(kept) { const given = 1; }\ninterface I { held: string; kept(): void }\n";
    let expected = [
        "Held=Type",
        "kept=Field",
        "given=Field",
        "told=Field",
        "told=Function",
        "given=Local",
        "held=Field",
        "given=Local",
        "kept=-",
        "held=Function",
        "kept=Local",
        "given=Local",
        "held=Field",
        "kept=Function",
    ];
    assert_eq!(contexts("a.ts", text), expected);
}

#[test]
fn code_skips_a_regex_literal_in_a_script() {
    let text = "const re = /(`+)[/`]\\/x/u;\n/** Read by `held`. */\nfunction told(kept) {\n\
                  return kept / 2 + /`/.test(kept) ? kept / told : (</a>);\n}\n";
    let expected = ["told=Function", "kept=Local", "kept=Local", "kept=Local", "kept=Local", "told=Local"];
    assert_eq!(contexts("a.tsx", text), expected);
}

#[test]
fn code_finds_the_context_of_each_identifier_in_c() {
    let text = "typedef struct { int held; char kept[4]; void (*told)(int given); } Held;\n\
                struct told { unsigned given : 3; };\nstatic int held(int kept) { int given = 1; return p->held; }\n\
                enum { HELD = 2 };\n";
    let expected = [
        "held=Field",
        "kept=Field",
        "told=Field",
        "given=Local",
        "Held=Type",
        "told=Type",
        "given=Field",
        "held=Function",
        "kept=Local",
        "given=Local",
        "held=-",
        "HELD=Other",
    ];
    assert_eq!(contexts("a.c", text), expected);
}

#[test]
fn code_allows_a_word_in_the_contexts_that_its_entry_names() {
    let text = "struct Kept { kept: u8 }\nfn kept(kept_count: u8) {\n    let kept = kept_count;\n    x.kept();\n}\n";
    let tree = Tree::new(&[("a/a.rs", text)]);
    let rules = tree.0.join("rules/house");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(rules.join("identifiers.txt"), "kept allow local field  # a vague participle\n").unwrap();
    let out = tree.run(&[rules.to_str().unwrap(), "a"]);
    assert_eq!(out.stdout, "a/a.rs:1: kept in Kept\na/a.rs:2: kept in kept\n");
    std::fs::write(rules.join("identifiers.txt"), "kept allow locla  # a vague participle\n").unwrap();
    let error = tree.try_run(&[rules.to_str().unwrap(), "a"]).err().unwrap();
    assert!(
        error.contains("identifiers.txt:1: `locla` is not a context, which is one of local, function, type, field")
    );
}

#[test]
fn code_forbids_a_question_word_only_as_the_whole_name_of_a_type() {
    for (word, name) in
        [("why", "Why"), ("what", "What"), ("how", "How"), ("when", "When"), ("where", "Where"), ("who", "Who")]
    {
        let constant = word.to_uppercase();
        let rust = format!(
            "struct {name} {{ {word}: u8 }}\nenum E {{ {name} }}\nconst {constant}: u8 = 1;\nstruct {name}Not;\n\
             fn {word}({word}: u8) {{\n    let {word} = {word};\n}}\n"
        );
        let python = format!("{word} = 1\nclass {name}: pass\n");
        let path = format!("{word}/{word}.rs");
        let tree = Tree::new(&[(&path, &rust), (&format!("{word}/b.py"), &python)]);
        let out = tree.run(&["claude@5/identifiers.txt", word]).stdout;
        let mut lines: Vec<&str> = out.lines().collect();
        lines.sort();
        assert_eq!(lines, [format!("{word}/b.py:2: {word} in {name}"), format!("{path}:1: {word} in {name}")]);
    }
}

/// What `claude@5` reports on stdout for the commit message `text` with `args`.
fn commit(text: &str, args: &[&str]) -> String {
    let tree = Tree::plain(&[("COMMIT_EDITMSG", text)]);
    let out = tree.run(&[&["claude@5", "--commit", "COMMIT_EDITMSG"], args].concat());
    assert_eq!(out.failed, !out.stdout.is_empty());
    out.stdout
}

#[test]
fn commit_checks_the_subject_and_body_as_prose() {
    let text = "feat(walk): add the file a request writes\n\nRead it afresh.\n";
    let expected = "COMMIT_EDITMSG:1: reject: object relative: \"the file a request writes\"\n\
                    COMMIT_EDITMSG:3: reject: anew afresh alike: \"afresh\"\n";
    assert_eq!(commit(text, &[]), expected);
    assert_eq!(commit("Correct the offset\n", &[]), "");
}

#[test]
fn commit_skips_comments_the_verbose_diff_trailers_and_generated_subjects() {
    let scissors = format!("# {0} >8 {0}", "-".repeat(24));
    for text in [
        "fix: correct the offset\n# read afresh\n".to_string(),
        format!("fix: correct the offset\n\n{scissors}\n# Do not modify.\n+// read afresh\n"),
        "fix: correct the offset\n\nReviewed-by: Afresh Afresh <a@example.com>\n".to_string(),
        "Revert \"read the file afresh\"\n\nThis reverts commit 3116939.\n".to_string(),
    ] {
        assert_eq!(commit(&text, &["--scope"]), "", "{text}");
    }
}

#[test]
fn commit_requires_a_type_and_a_listed_scope_only_with_scope() {
    for subject in ["feat: add a flag", "feat(lex): add a flag", "feat(walk,lex)!: add a flag", "fixup! add a flag"] {
        for args in [&["--scope"][..], &["--scope", "walk,lex"], &["--scope=walk,lex"]] {
            assert_eq!(commit(subject, args), "", "{subject} {args:?}");
        }
    }
    assert_eq!(commit("feat(cli): add a flag", &["--scope"]), "");
    let scope = "COMMIT_EDITMSG:1: reject: commit scope: \"cli\" is not one of walk, lex\n";
    assert_eq!(commit("feat(cli): add a flag", &["--scope", "walk,lex"]), scope);
    assert_eq!(commit("feat(walk,cli): add a flag", &["--scope", "walk,lex"]), scope);
    for subject in ["Add a flag", "feature: add a flag", "Feat: add a flag", "feat(): add a flag", "feat:add a flag"] {
        assert_eq!(commit(subject, &[]), "");
        assert!(commit(subject, &["--scope"]).starts_with("COMMIT_EDITMSG:1: reject: commit type: "), "{subject}");
    }
    // Comments and empty lines above the subject are not the subject.
    assert!(commit("# comment\n\nAdd a flag", &["--scope"]).starts_with("COMMIT_EDITMSG:3: "));
}

#[test]
fn commit_rejects_options_and_rulesets_that_do_not_apply() {
    let tree = Tree::plain(&[("COMMIT_EDITMSG", "Add a flag\n")]);
    let file = "COMMIT_EDITMSG";
    for (args, expected) in [
        (&["claude@5", file][..], "is checked with --commit COMMIT_EDITMSG"),
        (&["claude@5", "--scope", "walk"], "--scope applies only to --commit"),
        (&["claude@5", "--commit"], "--commit needs a file"),
        (&["claude@5", "--commit", "--scope"], "--commit needs a file"),
        (&["claude@5", "--commit", "missing"], "--commit missing: "),
        (&["claude@5", "--commit", file, "--scope="], "empty list of scopes"),
        (&["claude@5", "--commit", file, "src/"], "--commit cannot be used with src/"),
        (&["claude@5", "--commit", file, "--ext", ".rs"], "--commit cannot be used with --ext"),
        (&["claude@5", "--commit", file, "--unknown"], "unknown option --unknown"),
        (&["claude@5/strings", "--commit", file], "--commit checks only docs, not strings.txt"),
        (&["rust", "--commit", file], "rust has no docs.txt"),
    ] {
        let error = tree.try_run(args).err().unwrap();
        assert!(error.contains(expected), "{args:?}: {error}");
    }
    assert!(!tree.run(&["claude@5,rust", "--commit", file]).failed);
}

#[test]
fn the_built_in_ruleset_forbids_around_as_a_whole_name_except_of_a_variant() {
    let text = "struct Around;\nfn around() {}\nfn f(around: u8) {\n    let around = 1;\n}\n\
                enum TextObject { Around, Inside }\nstruct S { around: u8 }\nfn rotate_around_center() {}\n\
                fn g() {\n    let jump_around = np.around(1);\n}\n";
    let out = Tree::new(&[("a/around.rs", text)]).run(&["claude@5/identifiers"]);
    let names = [(1, "Around"), (2, "around"), (3, "around"), (4, "around"), (7, "around")];
    assert_eq!(out.stdout, names.map(|(line, name)| format!("a/around.rs:{line}: around in {name}\n")).concat());
}
