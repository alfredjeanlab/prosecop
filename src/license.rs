//! The recognition of license files by their name, size and text.

use regex::Regex;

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
    let disclaimers: [(usize, &Regex); 4] = [
        // MIT, BSD, ISC, zlib, Unicode and the Unlicense
        (4 << 10, regex!(r#"(?i)\bsoftware\s+(?:is|are)\s+provided\b[^.]{0,120}?["'`“‘]as[\s-]is\b"#)),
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
