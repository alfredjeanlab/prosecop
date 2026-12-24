//! The context of each identifier of a file, such as a local or a field.
//!
//! A context is found from the tokens around an identifier, without parsing. An identifier after `.`, `->` or `::`
//! is a use of a name that is declared elsewhere, so it has no context and is not checked. The one exception is an
//! assignment to `self.x` in Python or to `this.x` in a script, which declares the field `x`.

use crate::lex::{Lang, Token};

/// The kind of declaration that an identifier makes or the place where it is used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Context {
    /// A name that is neither a field nor a function, inside the parameters or the body of a function.
    Local,
    /// The name of a function where it is declared, or a name that is called.
    Function,
    /// The name of a type where it is declared, such as after `struct` or `class`.
    Type,
    /// The name of a field where it is declared, such as in the body of a struct or a class.
    Field,
    /// Any other name, such as a constant or a variant.
    Other,
}

impl Context {
    /// The contexts that a word list or `--allow` may name and the word that allows each.
    pub const ALLOWED: [(&str, Context); 4] = [
        ("local", Context::Local),
        ("function", Context::Function),
        ("type", Context::Type),
        ("field", Context::Field),
    ];

    /// Finds the context that `word` allows, such as `field`, or returns an error that lists the words of
    /// [`Context::ALLOWED`].
    pub fn from_word(word: &str) -> Result<Context, String> {
        Self::ALLOWED.iter().find(|(w, _)| *w == word).map(|&(_, context)| context).ok_or_else(|| {
            let contexts = Self::ALLOWED.map(|(w, _)| w).join(", ");
            format!("`{word}` is not a context, which is one of {contexts}")
        })
    }
}

/// The kind of brace block that decides the context of an identifier directly inside it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Function,
    /// The body of a struct, a union, a class or an interface.
    Type,
    /// The body of an enum.
    Enum,
    /// A Rust struct literal or pattern, such as `Run { elapsed: 0 }`.
    Literal,
    Other,
}

/// A block that is open and the depth of brackets at its start.
struct Open {
    block: Block,
    brackets: usize,
    indent: usize,
}

/// The finder of the context of each identifier of one file.
pub struct Contexts<'a> {
    text: &'a str,
    lang: Lang,
    blocks: Vec<Open>,
    /// The depth of parentheses and square brackets, and in Python of braces too.
    brackets: usize,
    /// The block that a keyword such as `fn` or `struct` opens at the next brace and the depth of brackets there.
    pending: Option<(Block, usize)>,
    /// The count of open blocks where a C `typedef` started.
    typedef: Option<usize>,
    /// The end of the last token.
    last_end: usize,
    started: bool,
    /// Whether the current token starts a Python line, and the indentation of that line.
    line_start: bool,
    indent: usize,
    /// Whether the parameters of a Python `def` have not ended.
    def_header: bool,
    /// The depth of brackets at a Python `lambda` whose parameters have not ended.
    lambda: Option<usize>,
}

impl<'a> Contexts<'a> {
    pub fn new(text: &'a str, lang: Lang) -> Contexts<'a> {
        Contexts {
            text,
            lang,
            blocks: Vec::new(),
            brackets: 0,
            pending: None,
            typedef: None,
            last_end: 0,
            started: false,
            line_start: false,
            indent: 0,
            def_header: false,
            lambda: None,
        }
    }

    /// Tracks the brackets and blocks that `token` opens or closes, and returns the context of an identifier to check.
    pub fn next(&mut self, token: &Token) -> Option<Context> {
        let (start, end) = match *token {
            Token::Ident(start, end) | Token::Str(start, end) => (start, end),
            Token::Punct(_, at) => (at, at + 1),
            Token::Test | Token::CfgTest => return None,
        };
        if self.lang == Lang::Python {
            self.python_line(start);
            let colon = self.text[self.last_end..start].contains(':');
            if self.lambda.is_some_and(|brackets| self.brackets < brackets || self.brackets == brackets && colon) {
                self.lambda = None;
            }
        }
        self.last_end = end;
        match *token {
            Token::Punct(c, _) => {
                self.punct(c, start);
                None
            }
            Token::Ident(..) => self.ident(start, end),
            _ => None,
        }
    }

    /// Notes whether the Python token at `start` starts a line, and closes the blocks that the line ends.
    ///
    /// A line starts after a newline outside brackets, unless a backslash before the newline continues the line.
    fn python_line(&mut self, start: usize) {
        let gap = &self.text[self.last_end..start];
        self.line_start = match (std::mem::replace(&mut self.started, true), gap.find('\n')) {
            (false, _) => true,
            (true, Some(newline)) => self.brackets == 0 && !gap[..newline].trim_end().ends_with('\\'),
            (true, None) => false,
        };
        if !self.line_start {
            return;
        }
        let line = &self.text[self.text[..start].rfind('\n').map_or(0, |k| k + 1)..start];
        self.indent = line.len() - line.trim_start().len();
        while self.blocks.last().is_some_and(|open| open.indent >= self.indent) {
            self.blocks.pop();
        }
    }

    fn punct(&mut self, c: u8, at: usize) {
        let python = self.lang == Lang::Python;
        match c {
            b'(' | b'[' => self.brackets += 1,
            b')' | b']' => {
                self.brackets = self.brackets.saturating_sub(1);
                self.def_header &= c == b']' || self.brackets > 0;
            }
            b'{' if python => self.brackets += 1,
            b'}' if python => self.brackets = self.brackets.saturating_sub(1),
            b'{' => {
                let block = self.opened(at);
                self.blocks.push(Open { block, brackets: self.brackets, indent: 0 });
                self.pending = None;
            }
            b'}' => {
                if let Some(open) = self.blocks.pop() {
                    self.brackets = open.brackets;
                }
                self.pending = None;
            }
            b';' => {
                if self.pending.is_some_and(|(_, brackets)| brackets == self.brackets) {
                    self.pending = None;
                }
                if self.typedef == Some(self.blocks.len()) {
                    self.typedef = None;
                }
            }
            _ => {}
        }
    }

    /// What the brace at `at` encloses.
    fn opened(&self, at: usize) -> Block {
        let before = before(self.text, at);
        let last = before.last().copied().unwrap_or(b'{');
        match self.pending {
            Some((Block::Function, _)) => return Block::Function,
            Some((block, _)) if last.is_ascii_alphanumeric() || matches!(last, b'_' | b'>' | b')') => return block,
            _ => {}
        }
        if before.ends_with(b"=>") || last == b')' && !self.in_function() {
            return Block::Function;
        }
        if self.lang == Lang::Rust {
            if self.in_function() && word_before(self.text, at).starts_with(|c: char| c.is_ascii_uppercase()) {
                return Block::Literal;
            }
            if self.innermost() == Some(Block::Enum) {
                return Block::Type;
            }
        }
        Block::Other
    }

    fn in_function(&self) -> bool {
        self.blocks.iter().any(|open| open.block == Block::Function)
    }

    fn innermost(&self) -> Option<Block> {
        self.blocks.last().map(|open| open.block)
    }

    /// Whether the innermost block is `block` and opened at the current depth of brackets.
    fn directly_in(&self, block: Block) -> bool {
        self.blocks.last().is_some_and(|open| open.block == block && open.brackets == self.brackets)
    }

    /// Classifies the identifier from `start` to `end` by its context, and notes the block that a keyword opens.
    ///
    /// It returns `None` for a use of a name that is declared elsewhere:
    ///
    /// - A name after `.` or `::`.
    /// - A key of a struct literal.
    /// - The name of a keyword argument in Python.
    fn ident(&mut self, start: usize, end: usize) -> Option<Context> {
        let (text, lang) = (self.text, self.lang);
        let name = &text[start..end];
        let before = before(text, start);
        let after = text[end..].trim_start().as_bytes();
        let colon = after.starts_with(b":") && !after.starts_with(b"::");
        let assign = after.starts_with(b"=") && !after.starts_with(b"==") && !after.starts_with(b"=>");
        let keyword = word_before(text, start);
        let call = after.starts_with(b"(");

        if before.ends_with(b"::") || before.ends_with(b"->") || before.ends_with(b".") && !before.ends_with(b"..") {
            let owner = word_before(text, before.len() - 1);
            let declares = match lang {
                Lang::Python => matches!(owner, "self" | "cls") && (assign || colon),
                Lang::Script => owner == "this" && assign,
                _ => false,
            };
            return declares.then_some(Context::Field);
        }

        if lang == Lang::Python && assign && self.in_arguments() {
            return None;
        }

        self.keyword(name, start);
        let function = match lang {
            Lang::Rust => keyword == "fn",
            Lang::Python => keyword == "def",
            Lang::Script => {
                keyword == "function" || before.ends_with(b"*") && word_before(text, before.len() - 1) == "function"
            }
            _ => false,
        };
        if function {
            return Some(Context::Function);
        }
        let types: &[&str] = match lang {
            Lang::Rust => &["struct", "enum", "union", "trait", "type"],
            Lang::Python => &["class"],
            Lang::Script => &["class", "interface", "type", "enum"],
            _ => &["struct", "union", "enum"],
        };
        if types.contains(&keyword) {
            return Some(Context::Type);
        }
        if self.directly_in(Block::Enum) {
            return Some(Context::Other);
        }
        let pointer = lang == Lang::C && before.ends_with(b"*") && after.starts_with(b")");
        let pointer =
            pointer && self.blocks.last().is_some_and(|o| o.block == Block::Type && o.brackets + 1 == self.brackets);
        if pointer || self.directly_in(Block::Type) && self.field(before, after, colon, assign) {
            return Some(Context::Field);
        }
        if call {
            let header = lang == Lang::C || lang == Lang::Script && self.pending.is_none();
            if header && !self.in_function() {
                self.pending = Some((Block::Function, self.brackets));
            }
            return Some(Context::Function);
        }
        if self.directly_in(Block::Literal) && colon {
            return None;
        }
        let parameter =
            self.pending.is_some_and(|(block, brackets)| block == Block::Function && self.brackets > brackets);
        if self.in_function() || parameter {
            return Some(Context::Local);
        }
        if self.typedef == Some(self.blocks.len()) && after.starts_with(b";") {
            return Some(Context::Type);
        }
        Some(Context::Other)
    }

    /// Whether an assignment at the current token in Python passes a keyword argument and does not declare a parameter.
    fn in_arguments(&self) -> bool {
        let parameter = self.def_header && self.brackets == 1 || self.lambda == Some(self.brackets);
        self.brackets > 0 && !parameter
    }

    /// Notes the block that the keyword `name` at `start` opens, if it is one.
    fn keyword(&mut self, name: &str, start: usize) {
        let block = match (self.lang, name) {
            (Lang::Python, "def" | "class") => {
                if self.line_start || word_before(self.text, start) == "async" {
                    let block = if name == "def" { Block::Function } else { Block::Type };
                    self.blocks.push(Open { block, brackets: 0, indent: self.indent });
                    self.def_header = name == "def";
                }
                return;
            }
            (Lang::Python, "lambda") => {
                self.lambda = Some(self.brackets);
                return;
            }
            (Lang::Python, _) => return,
            (Lang::Rust, "fn") | (Lang::Script, "function") => Block::Function,
            (Lang::Rust | Lang::C, "struct" | "union") | (Lang::Script, "class" | "interface") => Block::Type,
            (Lang::Rust | Lang::C | Lang::Script, "enum") => Block::Enum,
            (Lang::C, "typedef") => {
                self.typedef = Some(self.blocks.len());
                return;
            }
            _ => return,
        };
        self.pending = Some((block, self.brackets));
    }

    /// Whether an identifier between `before` and `after` declares a field directly in the body of a type.
    fn field(&self, before: &[u8], after: &[u8], colon: bool, assign: bool) -> bool {
        let last = before.last().copied().unwrap_or(b'{');
        match self.lang {
            Lang::Rust => colon,
            Lang::Script => {
                const MODIFIERS: &[&str] =
                    &["static", "private", "public", "protected", "readonly", "declare", "abstract", "override"];
                let starts = matches!(last, b'{' | b';' | b'}' | b'#')
                    || MODIFIERS.iter().any(|m| before.ends_with(m.as_bytes()));
                colon
                    || assign
                    || after.starts_with(b"?")
                    || after.starts_with(b"!")
                    || starts && after.starts_with(b";")
            }
            Lang::C => matches!(after.first(), Some(b';' | b',' | b'[' | b':')),
            Lang::Python => self.line_start && (colon || assign),
            _ => false,
        }
    }
}

/// The text before `at`, without the whitespace at its end.
fn before(text: &str, at: usize) -> &[u8] {
    text[..at].trim_end().as_bytes()
}

/// Skips any whitespace before `at` and slices out the run of ASCII word characters that ends there, such as a keyword.
///
/// The run is empty where the last character before the whitespace is not a word character.
fn word_before(text: &str, at: usize) -> &str {
    let text = text[..at].trim_end();
    let start = text.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').len();
    &text[start..]
}
