//! The check of vague words that name an error in Rust code.

use crate::lex::rust_code;
use crate::patterns::Found;
use crate::possessor::{Scan, words, written};

/// The names that the rule rejects for an error, unless the type says the same word.
const NAMES: &[&str] = &["why", "what"];

/// The place that binds a name, which decides whether the name may be as short as `e`.
#[derive(Clone, Copy, PartialEq)]
enum Binding {
    Variable,
    Parameter,
    ClosureParameter,
}

impl Binding {
    fn noun(self) -> &'static str {
        match self {
            Binding::Variable => "variable",
            Binding::Parameter => "parameter",
            Binding::ClosureParameter => "closure parameter",
        }
    }
}

/// Finds each local or parameter of the Rust code `text` that has a vague name and the written type of an error.
///
/// Each one is reported under `rule` with the names that fit its binding and type.
pub fn check(text: &str, rule: &'static str) -> Vec<Found> {
    let code = rust_code(text);
    let mut scan = Scan::new(&code, rule);
    let end = scan.len();
    for k in 0..end {
        match scan.text(k) {
            "let" => {
                let stop = type_end(&scan, k + 1, end);
                binding(&mut scan, (k + 1, stop), Binding::Variable);
            }
            "fn" if scan.is_name(k + 1) => {
                let generic = scan.text(k + 2) == "<";
                let open = if generic { scan.angle_close(k + 2, end) + 1 } else { k + 2 };
                if scan.text(open) == "(" {
                    let close = scan.partner(open);
                    parameters(&mut scan, (open + 1, close), Binding::Parameter);
                }
            }
            "|" if k > 0 && starts_expression(scan.text(k - 1)) => {
                let close = scan.find(k + 1, end, &["|", ";"]);
                parameters(&mut scan, (k + 1, close), Binding::ClosureParameter);
            }
            _ => {}
        }
    }
    scan.into_found()
}

/// Whether an expression may follow `token`, so that a `|` there opens the parameters of a closure.
fn starts_expression(token: &str) -> bool {
    matches!(
        token,
        "(" | "[" | "{" | "}" | "," | ";" | "=" | "=>" | ":" | "&" | "move" | "return" | "break" | "else" | "in"
    )
}

/// Scans from `k` inside a `let` to the token that ends its type, past any `=` inside angle brackets.
fn type_end(scan: &Scan, mut k: usize, end: usize) -> usize {
    loop {
        k = scan.find(k, end, &["<", "=", ";", "else"]);
        if scan.text(k) != "<" {
            return k;
        }
        k = scan.angle_close(k, end) + 1;
    }
}

/// Checks each of the parameters of `kind` in the range `list`, which commas separate.
fn parameters(scan: &mut Scan, list: (usize, usize), kind: Binding) {
    for part in scan.split(list.0, list.1) {
        binding(scan, part, kind);
    }
}

/// Checks the pattern and the type between `from` and `to`, such as `mut cause: io::Error`.
fn binding(scan: &mut Scan, (mut from, to): (usize, usize), kind: Binding) {
    while from < to {
        from = match scan.text(from) {
            "#" => scan.partner(from + 1) + 1,
            "mut" | "ref" | "&" => from + 1,
            _ => break,
        };
    }
    let name = scan.text(from);
    if !NAMES.contains(&name) || scan.text(from + 1) != ":" || from + 2 >= to {
        return;
    }
    let type_tokens: Vec<&str> = (from + 2..to).map(|t| scan.text(t)).collect();
    let type_words: Vec<String> =
        type_tokens.iter().filter(|t| t.starts_with(char::is_uppercase)).flat_map(|t| words(t)).collect();
    let has = |names: &[&str]| type_words.iter().any(|w| names.contains(&w.as_str()));
    let exception = has(&["exc", "exception", "exceptions"]);
    if has(&[name]) || !exception && !has(&["err", "error", "errors"]) {
        return;
    }
    let mut names = vec!["`err`", "`error`"];
    if kind != Binding::Parameter {
        names.insert(0, "`e`");
    }
    if exception {
        names.extend(["`exc`", "`exception`"]);
    }
    let last = names.pop().unwrap_or_default();
    let message = format!(
        "the {} `{name}` has the error type `{}` and could be {} or {last}",
        kind.noun(),
        written(&type_tokens),
        names.join(", "),
    );
    scan.report(from, message);
}
