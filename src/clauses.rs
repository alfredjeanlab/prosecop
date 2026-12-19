//! The check of a summary for clauses that are tacked onto its sentences after commas.
//!
//! Each word below follows a comma far more often in a summary that a model wrote than in a summary of Cranelift,
//! Wasmtime, regalloc2, ripgrep or the Rust standard library.

use crate::docs::sentences;
use crate::py_space;

/// The fewest words of a summary that the check reads, because a shorter summary has no room to pile up clauses.
const SHORTEST: usize = 9;

/// The most words of a tacked clause that the advice quotes for deletion.
///
/// A longer clause may carry a detail worth keeping, so the advice for one does not quote the clause.
const SHORT_CLAUSE: usize = 8;

/// The words that start a tacked clause after a comma, as in "The rows, which a view reads".
///
/// A word that ends in "ed" also starts one, as in "The rows, sorted by name".
const MARKERS: &str = concat!(
    "which whose where such each every both with as else the a an its their one none past read kept by ",
    "until once under named keeping from at unless on before of after since rather empty",
);

/// The words that start a clause after a comma as often in the summaries of those projects as in a model's.
///
/// A comma before one of them does not count toward two clauses, and a word here that ends in "ed" is not a marker.
const PLAIN: &str = concat!(
    "if but eg ie etc returning return returns otherwise used using like except not this it we panicking ",
    "when so then",
);

/// Describes the first clause that `summary` tacks on after a comma and the fix, or gives `None` where none is tacked.
///
/// The advice quotes each clause for deletion where every clause has at most [`SHORT_CLAUSE`] words.
///
/// - A clause is tacked on where its first word is one of [`MARKERS`] or ends in "ed".
/// - Two clauses after commas are tacked on where neither starts with a word of [`PLAIN`].
/// - The commas of a list, as in "a, b and c", do not start clauses.
pub fn tacked(summary: &str) -> Option<String> {
    if summary.split(py_space).filter(|w| !w.is_empty()).count() < SHORTEST {
        return None;
    }
    let text = regex!(r"\([^()]*\)").replace_all(summary, "");
    let mut clauses = Vec::new();
    for sentence in sentences(&text) {
        let parts: Vec<&str> = sentence.split(',').map(|part| part.trim_matches(py_space)).collect();
        let mut k = 1;
        while k < parts.len() {
            match list_end(&parts, k) {
                Some(end) => k = end + 1,
                None => {
                    let part = parts[k].trim_end_matches(['.', '!', '?']);
                    clauses.push((first_word(part), part.to_string()));
                    k += 1;
                }
            }
        }
    }
    let (problem, parts) = match clauses.iter().find(|(word, _)| marker(word)) {
        Some((word, part)) => (format!("tacks a clause onto a sentence with \", {word}\""), vec![part]),
        None => {
            let parts: Vec<&String> = clauses.iter().filter(|(word, _)| !among(PLAIN, word)).map(|(_, p)| p).collect();
            if parts.len() < 2 {
                return None;
            }
            (format!("tacks {} clauses onto its sentences after commas", parts.len()), parts)
        }
    };
    let short = parts.iter().all(|part| part.split(py_space).filter(|w| !w.is_empty()).count() <= SHORT_CLAUSE);
    let fix = if short {
        let quoted: Vec<String> = parts.iter().map(|part| format!("\", {part}\"")).collect();
        format!("so shorten it by rewording, or by deleting {}", quoted.join(" and "))
    } else {
        "so drop the clause rather than move it to another sentence or paragraph".to_string()
    };
    Some(format!("the first paragraph {problem}, {fix}"))
}

/// Searches `parts` for a list whose second item is `parts[start]`, as in "a, b, c or d", and gives its last index.
///
/// - Each item before the last has at most four words.
/// - The last item says "and", "or" or "nor" in its first five words.
/// - A list of one comma has its last item at `parts[start]`, which repeats its article after the conjunction, as in
///   "a comma, a semicolon or a full stop".
fn list_end(parts: &[&str], start: usize) -> Option<usize> {
    if repeats_article(parts[start]) {
        return Some(start);
    }
    let mut end = start;
    while end + 1 < parts.len() && parts[end].split(py_space).filter(|w| !w.is_empty()).count() <= 4 {
        end += 1;
        if parts[end].split(py_space).take(5).any(|w| matches!(w, "and" | "or" | "nor" | "eg")) {
            return Some(end);
        }
    }
    None
}

/// Whether `part` starts with an article and says it again after "and" or "or", as in "a semicolon or a full stop".
fn repeats_article(part: &str) -> bool {
    let words: Vec<String> =
        part.split(py_space).map(|w| if w == "an" { "a".into() } else { w.to_lowercase() }).collect();
    let Some(article) = words.first().filter(|w| matches!(w.as_str(), "a" | "the")) else { return false };
    words.windows(2).any(|pair| matches!(pair[0].as_str(), "and" | "or") && pair[1] == *article)
}

/// Lowers the first word of `part` and trims the punctuation after it.
///
/// The words "as in" and "such as" that start an example are the word "eg", as an example is not a clause.
fn first_word(part: &str) -> String {
    let lower = part.to_lowercase();
    if lower.starts_with("as in ") || lower.starts_with("such as ") {
        return "eg".to_string();
    }
    let word = lower.split(py_space).next().unwrap_or_default();
    word.trim_end_matches(|c: char| !c.is_alphanumeric()).to_string()
}

/// Whether `word` is one of [`MARKERS`] or ends in "ed", so that it starts a tacked clause.
fn marker(word: &str) -> bool {
    among(MARKERS, word) || word.len() > 3 && word.ends_with("ed") && !among(PLAIN, word)
}

/// Whether `word` is one of the space-separated `words`.
fn among(words: &str, word: &str) -> bool {
    words.split(' ').any(|w| w == word)
}
