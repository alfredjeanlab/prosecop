//! The recognition of license files by their name, size and text, and of license headers by their sentences.

use std::borrow::Cow;

use regex::Regex;

use crate::lex::Lang;

/// Whether `name` is a name for a license file, such as `LICENSE-MIT`, `MIT-LICENSE.txt` or `Apache-2.0.md`.
///
/// The only suffixes are `.md`, `.rst` and `.txt`, so that `license.rs` is still code. A dot elsewhere comes before a
/// digit or the label of a license, as in `LICENSE.MIT`.
pub fn is_name(name: &str) -> bool {
    regex!(
        r"(?ix) ^ (?:
            (?: licen[sc]e s? | copying (?: \.lesser )? ) (?: [-_] (?: [^.] | \.\d )* )?
            | (?: mit | apache | bsd | isc | zlib | [al]?gpl | mpl | unlicense ) (?: [^.] | \.\d )*
            | (?: [^.] | \.\d )* \.? (?: mit | apache | bsd | isc | zlib | gpl | mpl | licen[sc]e )
        ) (?: \.(?: md | rst | txt ) )? $"
    )
    .is_match(name)
}

/// Whether `text` has the warranty disclaimer of a common license and is not much longer than that license.
///
/// The limit in bytes leaves room for copyright lines, but a longer file has prose of its own to check.
pub fn is_text(text: &str) -> bool {
    let disclaimers: [(usize, &Regex); 5] = [
        // MIT, BSD, ISC, zlib, Unicode and the Unlicense
        (4 << 10, regex!(r#"(?i)\bsoftware\s+(?:is|are)\s+provided\b[^.]{0,120}?["'`“‘]as[\s-]is\b"#)),
        // The SIL Open Font License
        (6 << 10, regex!(r#"(?i)\bfont\s+software\s+is\s+provided\b[^.]{0,120}?["'`“‘]as\s+is\b"#)),
        // Apache and CC0
        (
            16 << 10,
            regex!(r#"(?i)\boffers\s+the\s+work\s+as-is\b|\bprovides\s+the\s+work\b[^.]{0,120}?["'`“‘]as\s+is\b"#),
        ),
        // MPL
        (24 << 10, regex!(r#"(?i)\bcovered\s+software\s+is\s+provided\b[^.]{0,120}?["'`“‘]as\s+is\b"#)),
        // GPL, AGPL and LGPL, whose version 3 refers to the disclaimer of the GPL
        (
            48 << 10,
            regex!(
                r#"(?i)\bprovide\s+the\s+(?:program|library)\s+["'`“‘]as\s+is\b|\bincorporates\s+the\s+terms\s+and\s+conditions\s+of\s+version\s+3\b"#
            ),
        ),
    ];
    disclaimers.iter().any(|(limit, disclaimer)| text.len() <= *limit && disclaimer.is_match(text))
}

/// Compiles the sentences of `license-headers.regex` into a pattern that matches a paragraph of only those sentences.
fn header() -> &'static Regex {
    lazy!(Regex, {
        let mut names: Vec<(&str, String)> = Vec::new();
        let mut sentences = Vec::new();
        for line in include_str!("license-headers.regex").lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (name, pattern) = match line.split_once(" = ") {
                Some((name, pattern)) if name.starts_with('$') => (Some(name), pattern),
                _ => (None, line),
            };
            let pattern = pattern.replace(' ', r"\s+").replace('"', "[\"'`“”‘’]{1,2}");
            let pattern = names.iter().fold(pattern, |p, (name, value)| p.replace(name, value));
            match name {
                Some(name) => names.push((name, pattern)),
                None => sentences.push(pattern),
            }
        }
        Regex::new(&format!(r"(?i)^(?:(?:{})(?:\s+|$))+$", sentences.join("|"))).unwrap()
    })
}

/// Whether every sentence of `paragraph` is one of a license header.
fn is_header(paragraph: &str) -> bool {
    // Few files have a header, and this pattern takes much less time to compile than that of every sentence.
    regex!(r"(?i)copyright|\(c\)|©|licen[sc]e|this file is part of|permission|redistribut|software").is_match(paragraph)
        && header().is_match(paragraph)
}

/// Strips the comment marker from a line at the top of a file of `lang`.
///
/// - `Some(Some(text))` is a line that a check of docs reads.
/// - `Some(None)` is a line that it does not read, such as a plain comment of Rust.
/// - `None` is a line after the comments.
fn comment(line: &str, lang: Lang) -> Option<Option<&str>> {
    let line = line.trim();
    match lang {
        _ if line.is_empty() => Some(Some("")),
        Lang::Rust if line.starts_with("//!") => Some(Some(line[3..].trim())),
        Lang::Rust if line.starts_with("//") && !line.starts_with("///") => Some(None),
        Lang::Make | Lang::Docker | Lang::Toml if line.starts_with("#!") => Some(None),
        Lang::Docker if regex!(r"(?i)^#\s*(?:syntax|escape|check)\s*=").is_match(line) => Some(None),
        Lang::Make | Lang::Docker | Lang::Toml if line.starts_with('#') => {
            Some(Some(line.trim_start_matches('#').trim()))
        }
        _ => None,
    }
}

/// Finds the offset after the paragraphs of a license header that start `body`, or 0 where it does not have a header.
///
/// `read` gives the text of a line as [`comment`] does. The search ends at the first paragraph with another sentence.
fn header_end<'a>(body: &'a str, read: impl Fn(&'a str) -> Option<Option<&'a str>>) -> usize {
    let (mut end, mut at) = (0, 0);
    let mut paragraph = String::new();
    // The empty line after the last ends its paragraph.
    for line in body.split_inclusive('\n').chain([""]) {
        let text = read(line);
        match text {
            Some(Some(text)) if !text.is_empty() => {
                paragraph.push_str(text);
                paragraph.push('\n');
            }
            _ => {
                if !paragraph.is_empty() {
                    if !is_header(paragraph.trim_end()) {
                        break;
                    }
                    end = at;
                    paragraph.clear();
                }
                match text {
                    // The empty lines after a header are part of it.
                    Some(Some(_)) if end == at && end > 0 => end += line.len(),
                    Some(_) => {}
                    None => break,
                }
            }
        }
        at += line.len();
    }
    end
}

/// Removes the license header at the top of `text`, and keeps the line number of all that follows it.
///
/// A header may be in a Rust module doc, a Python module docstring or the comments at the top of another file.
/// Only whole paragraphs of known sentences are removed, so a paragraph that also has other prose is still checked.
pub fn without_header(text: Cow<str>, lang: Lang) -> Cow<str> {
    let (quote, start, end) = match lang {
        Lang::Rust | Lang::Make | Lang::Docker | Lang::Toml => (0, 0, header_end(&text, |line| comment(line, lang))),
        Lang::Python => {
            let docstring = regex!(r#"^(?:[ \t]*(?:#[^\n]*)?\n)*([rRuU]?(?:"""|'''))"#).captures(&text);
            let Some(open) = docstring.and_then(|c| c.get(1)) else { return text };
            let start = open.end();
            let Some(len) = text[start..].find(&text[start - 3..start]) else { return text };
            let body = &text[start..start + len];
            (open.start(), start, start + header_end(body, |line| Some(Some(line.trim()))))
        }
        _ => return text,
    };
    if end == start {
        return text;
    }
    // The opening quotes move to the first line after the header.
    let breaks = "\n".repeat(text[start..end].matches('\n').count());
    Cow::Owned([&text[..quote], &breaks, &text[quote..start], &text[end..]].concat())
}
