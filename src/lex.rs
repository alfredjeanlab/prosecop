//! The language of a file, and a lexer for each that `code` reads, which finds identifiers and test attributes.
//!
//! It loops over bytes and tries a literal only where one can start.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    Script,
    C,
    /// Markdown or plain text.
    Prose,
    /// A Makefile, whose comments are the only text that is checked.
    Make,
    /// A Dockerfile or Containerfile, whose comments are the only text that is checked.
    Docker,
    /// A TOML file, whose comments are the only text that is checked.
    Toml,
}

impl Lang {
    /// Detects the language of a file from its name, or `None` where a check does not read files of that name.
    ///
    /// Most files are known by their extension, and a Makefile or a Dockerfile by its whole name. A dot at the start of
    /// a name, as in a hidden file, does not start an extension.
    pub fn from_name(name: &str) -> Option<Lang> {
        match name {
            "Makefile" | "makefile" | "GNUmakefile" => return Some(Lang::Make),
            "Dockerfile" | "Containerfile" => return Some(Lang::Docker),
            _ if name.starts_with("Dockerfile.") || name.starts_with("Containerfile.") => return Some(Lang::Docker),
            // A file of CMake code or of Python requirements is named as text, but it is not prose.
            "CMakeLists.txt" => return None,
            _ if name.starts_with("requirements") && name.ends_with(".txt") => return None,
            _ => {}
        }
        let stem = name.trim_start_matches('.');
        match stem.rfind('.').map(|i| &stem[i..]) {
            Some(".rs") => Some(Lang::Rust),
            Some(".py") => Some(Lang::Python),
            Some(".ts" | ".tsx" | ".js" | ".jsx" | ".mjs") => Some(Lang::Script),
            Some(".c" | ".h") => Some(Lang::C),
            Some(".md" | ".txt") => Some(Lang::Prose),
            Some(".mk" | ".make") => Some(Lang::Make),
            Some(".dockerfile" | ".containerfile") => Some(Lang::Docker),
            Some(".toml") => Some(Lang::Toml),
            _ => None,
        }
    }
}

pub enum Token {
    /// An identifier, by its byte range.
    Ident(usize, usize),
    /// A `#[test]` attribute or one of a test framework, such as `#[tokio::test]`.
    Test,
    /// A `#[cfg(test)]` attribute.
    CfgTest,
    /// A brace, a parenthesis, a square bracket or a `;` outside comments and literals, by its byte and offset.
    Punct(u8, usize),
    /// A string literal, by the byte range of its quotes and any prefix.
    Str(usize, usize),
}

/// Whether `c` matches Python's `\w`, and whether it matches `\d`.
fn class(c: char) -> (bool, bool) {
    if c.is_ascii() {
        return (c.is_ascii_alphanumeric() || c == '_', c.is_ascii_digit());
    }
    let mut buffer = [0; 4];
    match regex!(r"^(?:(\p{Nd})|[\p{L}\p{N}_])").captures(c.encode_utf8(&mut buffer)) {
        Some(caps) => (true, caps.get(1).is_some()),
        None => (false, false),
    }
}

/// Returns the character at byte `i` of `text` and its length in bytes, or `\0` and 1 at the end of the text.
fn char_at(text: &str, i: usize) -> (char, usize) {
    let c = text[i..].chars().next().unwrap_or('\0');
    (c, c.len_utf8())
}

/// Whether each ASCII byte is a word character.
const WORD: [bool; 128] = {
    let mut table = [false; 128];
    let mut c = 0;
    while c < 128 {
        table[c] = (c as u8).is_ascii_alphanumeric() || c == b'_' as usize;
        c += 1;
    }
    table
};

/// Whether each byte is one that no token of any language starts with.
const PLAIN: [bool; 256] = {
    let mut table = [false; 256];
    let mut c = 0;
    while c < 128 {
        table[c] = !WORD[c]
            && !matches!(c as u8, b'/' | b'"' | b'\'' | b'#' | b'`' | b'{' | b'}' | b';' | b'(' | b')' | b'[' | b']');
        c += 1;
    }
    table
};

/// Skips the word characters at `i`, which are those that Python's `\w` matches, and returns the offset after them.
pub fn word_end(text: &str, mut i: usize) -> usize {
    let b = text.as_bytes();
    while i < b.len() {
        if b[i] < 0x80 {
            if !WORD[usize::from(b[i])] {
                break;
            }
            i += 1;
        } else {
            let (c, len) = char_at(text, i);
            if !class(c).0 {
                break;
            }
            i += len;
        }
    }
    i
}

/// The offset after the delimiter that closes the one at `start`, counting nested pairs of `open` and `close`.
pub fn closing(b: &[u8], start: usize, open: &[u8], close: &[u8]) -> usize {
    let mut depth = 0i64;
    let mut i = start;
    while i < b.len() {
        if b[i..].starts_with(open) {
            depth += 1;
            i += open.len();
        } else if b[i..].starts_with(close) {
            depth -= 1;
            i += close.len();
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

/// Finds the offset after the quote that closes the one at `q`, skipping each character after a backslash.
///
/// It returns `None` where the text ends first, or where a line ends first and `newline` is false.
fn quoted(b: &[u8], q: usize, newline: bool) -> Option<usize> {
    let quote = b[q];
    let mut i = q + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == quote => return Some(i + 1),
            b'\n' if !newline => return None,
            _ => i += 1,
        }
    }
    None
}

/// Finds the offset after the Rust character literal whose quote is at `q`, or `None` where the quote starts a lifetime
/// or a label instead.
fn rust_char(text: &str, q: usize) -> Option<usize> {
    let b = text.as_bytes();
    match *b.get(q + 1)? {
        b'\\' => {
            b.get(q + 2)?;
            let (c, len) = char_at(text, q + 2);
            if c == '\n' {
                return None;
            }
            let from = q + 2 + len;
            let end = from + memchr::memchr2(b'\'', b'\n', &b[from..])?;
            (b[end] == b'\'').then_some(end + 1)
        }
        b'\'' | b'\n' => None,
        _ => {
            let (_, len) = char_at(text, q + 1);
            (b.get(q + 1 + len) == Some(&b'\'')).then_some(q + 2 + len)
        }
    }
}

/// Finds the offset after the raw string literal whose `r` is at `r`.
///
/// It returns `None` where a string does not follow the `r` and its hashes, or where the string is not closed.
fn rust_raw(b: &[u8], r: usize) -> Option<usize> {
    let hashes = b[r + 1..].iter().take_while(|&&c| c == b'#').count();
    let open = r + 1 + hashes;
    if b.get(open) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.resize(1 + hashes, b'#');
    Some(open + 1 + memchr::memmem::find(&b[open + 1..], &close)? + close.len())
}

/// Skips the whitespace at `i` of `text`, which is any character that Python's `str.isspace` accepts, and returns the
/// offset after it.
fn after_space(text: &str, mut i: usize) -> usize {
    while i < text.len() {
        let (c, len) = char_at(text, i);
        if !crate::py_space(c) {
            break;
        }
        i += len;
    }
    i
}

/// Checks whether the attribute at `at` is `#[cfg(test)]` or declares a test, and returns the matching token and the
/// offset after the `]`.
///
/// A test may be declared by `#[test]` or by the test attribute of a crate, such as `#[tokio::test]`. The result is
/// `None` for any other attribute, including an inner one such as `#![cfg(test)]`.
fn test_attribute(text: &str, at: usize) -> Option<(usize, Token)> {
    let b = text.as_bytes();
    if b.get(at + 1) != Some(&b'[') {
        return None;
    }
    let mut i = after_space(text, at + 2);
    if text[i..].starts_with("cfg") && word_end(text, i) == i + 3 {
        let mut k = after_space(text, i + 3);
        for part in ["(", "test", ")", "]"] {
            if !text[k..].starts_with(part) || part == "test" && word_end(text, k) != k + 4 {
                return None;
            }
            k = after_space(text, k + part.len());
        }
        return Some((k, Token::CfgTest));
    }
    // A longer run of segments ends at the same `]`, so the first `test` decides the match.
    loop {
        let end = word_end(text, i);
        if &text[i..end] == "test" {
            return Some((end + memchr::memchr(b']', &b[end..])? + 1, Token::Test));
        }
        if end == i || !b[end..].starts_with(b"::") {
            return None;
        }
        i = end + 2;
    }
}

/// Finds the offset after the Python string literal whose first quote is at `q`, which may be triple-quoted.
///
/// A triple quote that is not closed is read as an empty string, such as `''`, and then a quote of its own.
fn python_string(b: &[u8], q: usize) -> Option<usize> {
    let quote = b[q];
    if b[q..].starts_with(&[quote; 3]) {
        let mut i = q + 3;
        while i < b.len() {
            if b[i..].starts_with(&[quote; 3]) {
                return Some(i + 3);
            }
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
    }
    quoted(b, q, false)
}

/// Copies the Rust code `text` with each comment, string literal and character literal blanked, so offsets still match.
///
/// A blanked byte becomes a space, except a newline, which stays so that lines match too.
pub fn rust_code(text: &str) -> String {
    let b = text.as_bytes();
    let mut code = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let end = match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => Some(memchr::memchr(b'\n', &b[i..]).map_or(b.len(), |k| i + k)),
            b'/' if b.get(i + 1) == Some(&b'*') => Some(closing(b, i, b"/*", b"*/")),
            b'"' => Some(quoted(b, i, true).unwrap_or(b.len())),
            b'\'' => rust_char(text, i),
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let end = word_end(text, i);
                let literal = matches!(b.get(end), Some(b'"' | b'\'' | b'#'));
                match literal.then(|| prefixed(text, Lang::Rust, i, end)).flatten() {
                    Some(stop) => Some(stop),
                    None => {
                        i = end;
                        continue;
                    }
                }
            }
            _ => None,
        };
        match end {
            Some(end) => {
                for c in &mut code[i..end] {
                    if *c != b'\n' {
                        *c = b' ';
                    }
                }
                i = end;
            }
            None => i += 1,
        }
    }
    // Each blanked range starts and ends at a character boundary, so the code is still UTF-8.
    String::from_utf8(code).unwrap_or_else(|_| text.to_string())
}

/// Calls `f` with every identifier and test attribute of `text` outside comments and string literals, and with every
/// string literal, in order.
pub fn tokens(text: &str, lang: Lang, mut f: impl FnMut(Token)) {
    let b = text.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if PLAIN[usize::from(c)] {
            i += 1;
            continue;
        }
        match (lang, c) {
            (Lang::Python, b'#') => i = memchr::memchr(b'\n', &b[i..]).map_or(n, |k| i + k),
            (Lang::Python, b'\'' | b'"') => i = string(&mut f, i, python_string(b, i)),
            (_, b'/') if lang != Lang::Python && b.get(i + 1) == Some(&b'/') => {
                i = memchr::memchr(b'\n', &b[i..]).map_or(n, |k| i + k);
            }
            (Lang::Rust, b'/') if b.get(i + 1) == Some(&b'*') => i = closing(b, i, b"/*", b"*/"),
            (_, b'/') if lang != Lang::Python && b.get(i + 1) == Some(&b'*') => {
                match memchr::memmem::find(&b[i + 2..], b"*/") {
                    Some(k) => i += 2 + k + 2,
                    None => i += 1,
                }
            }
            (Lang::Script, b'/') if let Some(end) = regex_end(text, i) => i = end,
            (Lang::Rust, b'"') => i = string(&mut f, i, quoted(b, i, true)),
            (Lang::Rust, b'\'') => i = rust_char(text, i).unwrap_or(i + 1),
            (Lang::Rust, b'#') => match test_attribute(text, i) {
                Some((end, token)) => {
                    f(token);
                    i = end;
                }
                None => i += 1,
            },
            (_, b'{' | b'}' | b';' | b'(' | b')' | b'[' | b']') => {
                f(Token::Punct(c, i));
                i += 1;
            }
            (Lang::Script | Lang::C, b'"' | b'\'') | (Lang::Script, b'`') => {
                i = string(&mut f, i, quoted(b, i, c == b'`'));
            }
            (_, b'A'..=b'Z' | b'a'..=b'z' | b'_') => {
                let end = word_end(text, i);
                // A prefix of a literal is always followed by a quote or, in a raw string, by `#`.
                if matches!(b.get(end), Some(b'"' | b'\'' | b'#'))
                    && let Some(stop) = prefixed(text, lang, i, end)
                {
                    i = string(&mut f, i, Some(stop));
                    continue;
                }
                f(Token::Ident(i, end));
                i = end;
            }
            (_, b'0'..=b'9') => i = word_end(text, i),
            (_, 0x80..) => {
                let (ch, len) = char_at(text, i);
                i = if class(ch).1 { word_end(text, i) } else { i + len };
            }
            _ => i += 1,
        }
    }
}

/// Finds the offset after the flags of the script regex literal that starts with the `/` at `i`.
///
/// It returns `None` where the `/` is a division, which follows an operand, or where the literal is not closed on its line.
///
/// - An operand ends with a word that is not a keyword, a digit, `)`, `]` or `}`.
/// - A `/` after `<` starts a closing JSX tag, such as `</a>`.
/// - A `/` inside a class such as `[/]` does not close the literal.
fn regex_end(text: &str, i: usize) -> Option<usize> {
    const KEYWORDS: &[&str] =
        &["return", "typeof", "case", "do", "else", "in", "of", "new", "delete", "void", "throw", "yield", "await"];
    let before = text[..i].trim_end();
    let last = before.bytes().last().unwrap_or(b'{');
    let word = word_before(before);
    let operand = !word.is_empty() && !KEYWORDS.contains(&word) || matches!(last, b')' | b']' | b'}' | b'<' | b'$');
    if operand || !last.is_ascii() {
        return None;
    }
    let b = text.as_bytes();
    let mut class = false;
    let mut k = i + 1;
    while let Some(&c) = b.get(k) {
        match c {
            b'\n' | b'\r' => return None,
            b'\\' => k += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(word_end(text, k + 1)),
            _ => {}
        }
        k += 1;
    }
    None
}

/// Slices out the run of ASCII word characters at the end of `text`, which is empty where `text` does not end with one.
fn word_before(text: &str) -> &str {
    &text[text.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').len()..]
}

/// Reports the string literal from `start` to `end` to `f`, and returns `end`.
///
/// If the literal is not closed, `f` is not called and the result is the offset after the opening quote.
fn string(f: &mut impl FnMut(Token), start: usize, end: Option<usize>) -> usize {
    match end {
        Some(end) => {
            f(Token::Str(start, end));
            end
        }
        None => start + 1,
    }
}

/// Finds the offset after the string literal that the word from `i` to `end` prefixes, such as `rb` in `rb'…'`.
///
/// It returns `None` where the word is not the prefix of a string literal.
///
/// - A Python prefix has at most two of the letters `r`, `b`, `u` and `f` in either case.
/// - A Rust prefix is `r` or `br` for a raw string, and `b` for a byte string or a byte.
fn prefixed(text: &str, lang: Lang, i: usize, end: usize) -> Option<usize> {
    let b = text.as_bytes();
    let prefix = &b[i..end];
    match lang {
        Lang::Python => {
            let letters = prefix.iter().all(|c| b"rbufRBUF".contains(c));
            if prefix.len() > 2 || !letters || !matches!(b.get(end), Some(b'\'' | b'"')) {
                return None;
            }
            python_string(b, end)
        }
        Lang::Rust => {
            let r = if prefix[0] == b'b' { i + 1 } else { i };
            if b.get(r) == Some(&b'r')
                && let Some(stop) = rust_raw(b, r)
            {
                return Some(stop);
            }
            if prefix[0] != b'b' {
                return None;
            }
            match b.get(i + 1) {
                Some(b'"') => quoted(b, i + 1, true),
                Some(b'\'') => rust_char(text, i + 1),
                _ => None,
            }
        }
        Lang::Script | Lang::C | Lang::Prose | Lang::Make | Lang::Docker | Lang::Toml => None,
    }
}
