//! The detection of minified files by name and by text.

use crate::lex::Lang;

/// The fewest bytes of a line that is longer than people write code.
const LONG_LINE: usize = 300;
/// The most bytes for each bracket or semicolon in a line of minified code.
///
/// Encoded data and long messages have fewer of them, so a long literal does not make its file minified.
const BYTES_PER_MARK: usize = 50;

/// Whether `name` marks a minified script or stylesheet or its source map, as in `app.min.js` or `app-min.css.map`.
pub fn is_name(name: &str) -> bool {
    let name = name.strip_suffix(".map").unwrap_or(name);
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        matches!(extension, "js" | "mjs" | "cjs" | "css") && (stem.ends_with(".min") || stem.ends_with("-min"))
    })
}

/// Whether long lines that are dense with code make up most of the `text` of a file of `lang`.
///
/// Only a script can be minified. A few short lines do not matter, because a bundle may keep the line breaks of its
/// license comments and template literals.
pub fn is_text(text: &str, lang: Lang) -> bool {
    if lang != Lang::Script || text.len() < LONG_LINE {
        return false;
    }
    let dense = |line: &&str| {
        let marks = || line.bytes().filter(|b| matches!(b, b'(' | b')' | b'{' | b'}' | b';')).count();
        line.len() >= LONG_LINE && marks() * BYTES_PER_MARK >= line.len()
    };
    text.lines().filter(dense).map(str::len).sum::<usize>() * 2 > text.len()
}
