//! The check of the word "of" in the names that Rust code declares.
//!
//! In a name, "of" marks a possessor, so `theme_of(doc)` is the theme of `doc`. Rust puts a possessor in the receiver,
//! as in `doc.theme()`, so a name may say "X of Y" only where Y cannot be the receiver.
//!
//! - Y is a type, or a value of any type, as in `size_of::<T>()` and `type_name_of_val(&x)`.
//! - Y is an operand next to the receiver, as in `a.is_prefix_of(b)` and `matches.index_of(id)`.
//!
//! A name may also say "of" where the word does not mark a possessor.
//!
//! - It may be part of a term, such as `end_of_file`, `day_of_year`, `power_of_two` or `slice_of_cells`.
//! - It may end a compound preposition, such as `out_of` or `as_of`.
//! - It may be in the name of a language builtin, such as `size_of`, `type_of` or `index_of`.
//! - It may mirror a foreign name, such as a field of a `#[repr(C)]` struct or a name that breaks Rust's case.
//!
//! The names inside a macro are not checked, because a macro takes tokens of any type. The names of a trait impl
//! belong to the trait, and the name of a test is a sentence, so neither is checked either.

use crate::lex::{rust_code, word_end};
use crate::patterns::Found;

/// The words that make a term with "of" and the word after it, so that "of" in the term does not mark a possessor.
const TERM_HEADS: &[&str] = &[
    // A place within a whole.
    "end",
    "start",
    "beginning",
    "middle",
    "rest",
    "top",
    "bottom",
    "first",
    "second",
    "last",
    "nth",
    // A unit of time within a longer one.
    "time",
    "minute",
    "hour",
    "day",
    "weekday",
    "week",
    "month",
    "quarter",
    "year",
    "part",
    // A number that is made from another.
    "power",
    "multiple",
    "sum",
    "product",
    // A container of an element type.
    "slice",
    "array",
    "vec",
    "list",
    "set",
    "map",
    "tuple",
];

/// The words before "of" that keep it from marking a possessor, so that a name may end with them.
///
/// - Some join "of" into one preposition, such as "out of" and "as of".
/// - Some pick members of a whole, such as "one of" and "any of".
const PREPOSITIONS: &[&str] = &[
    "out",
    "as",
    "instead",
    "because",
    "ahead",
    "inside",
    "outside",
    "regardless",
    "left",
    "right",
    "one",
    "any",
    "all",
    "each",
    "none",
    "some",
    "both",
    "either",
    "neither",
    "most",
];

/// The builtins of common languages whose names are exempt.
///
/// A longer name is not exempt, so `size_of_heap` still marks a possessor. A builtin that is one word, such as
/// `sizeof` or `typeof`, does not have "of" as a word and needs no entry.
const BUILTINS: &[&str] = &[
    // Rust has `size_of`, `align_of_val` and `offset_of!`, and Zig has `@sizeOf`, `@alignOf`, `@offsetOf` and `@TypeOf`.
    "size_of",
    "size_of_val",
    "align_of",
    "align_of_val",
    "min_align_of_val",
    "offset_of",
    "type_of",
    "type_name_of_val",
    // C++ has `std::alignment_of`, and Swift has `MemoryLayout.size(ofValue:)` and `MemoryLayout.stride(ofValue:)`.
    "alignment_of",
    "stride_of",
    "size_of_value",
    "alignment_of_value",
    "stride_of_value",
    // Ruby has `ObjectSpace.memsize_of` and `instance_of?`, and Java has `instanceof`.
    "memsize_of",
    "memsize_of_all",
    "instance_of",
    // Java, C#, Zig and the `operator` module of Python have `indexOf`.
    "index_of",
];

/// The bounds that every type meets or that only limit a lifetime, so that a parameter with no others is any type.
const MARKERS: &[&str] = &["Sized", "Send", "Sync", "Unpin", "Any"];

/// The words that mark every member of a whole rather than a possessor, such as "each" in `rows_of_each`.
const DETERMINERS: &[&str] = &["each", "all", "every", "any", "a", "an", "the", "its", "their", "both", "one", "some"];

/// The words that count, so that "number of rows" is better said as `row_count`.
const COUNTS: &[&str] = &["number", "count", "num", "nr"];

/// Finds each name that the Rust code `text` declares whose "of" marks a possessor that could be the receiver.
///
/// Each one is reported under `rule` with advice that fits the kind of item and its signature.
pub fn check(text: &str, rule: &'static str) -> Vec<Found> {
    let code = rust_code(text);
    let mut scan = Scan::new(&code, rule);
    if !scan.tokens.iter().any(|t| t.text.len() >= 2 && has_possessive(t.text)) {
        return Vec::new();
    }
    let end = scan.len();
    scan.block(0, end, &Place::Module, false);
    scan.found
}

/// A token of Rust code without comments or literals.
#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    at: usize,
}

/// Splits `code` into words, lifetimes, the operators `->`, `=>` and `::`, and single characters.
fn tokens(code: &str) -> Vec<Token<'_>> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let len = if c.is_ascii_whitespace() {
            i += 1;
            continue;
        } else if c == b'_' || c.is_ascii_alphanumeric() || c >= 0x80 {
            let end = word_end(code, i);
            if end > i { end - i } else { code[i..].chars().next().map_or(1, char::len_utf8) }
        } else if c == b'\'' && b.get(i + 1).is_some_and(|&n| n == b'_' || n.is_ascii_alphabetic()) {
            word_end(code, i + 1) - i
        } else if matches!(&b[i..b.len().min(i + 2)], b"->" | b"=>" | b"::") {
            2
        } else {
            1
        };
        out.push(Token { text: &code[i..i + len], at: i });
        i += len;
    }
    out
}

/// Pairs the index of each bracket, parenthesis and brace of `tokens` with the index of its partner.
///
/// A bracket without a partner is paired with the end of the tokens.
fn partners(tokens: &[Token]) -> Vec<usize> {
    let mut partners = vec![usize::MAX; tokens.len()];
    let mut open = Vec::new();
    for (k, token) in tokens.iter().enumerate() {
        match token.text {
            "(" | "[" | "{" => open.push(k),
            ")" | "]" | "}" => {
                if let Some(start) = open.pop() {
                    partners[start] = k;
                    partners[k] = start;
                }
            }
            _ => {}
        }
    }
    for start in open {
        partners[start] = tokens.len();
    }
    partners
}

/// Whether `name` has "of" as one of its words.
fn has_possessive(name: &str) -> bool {
    words(name).iter().any(|w| w == "of")
}

/// Splits `name` into lowercase words at underscores and changes of case, as in `HTTPServer` to `http server`.
pub fn words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words: Vec<String> = Vec::new();
    for (k, &c) in chars.iter().enumerate() {
        if c == '_' {
            continue;
        }
        let previous = k.checked_sub(1).map(|k| chars[k]);
        let next_lower = chars.get(k + 1).is_some_and(|c| c.is_lowercase());
        let starts = match previous {
            None | Some('_') => true,
            Some(p) => c.is_uppercase() && (!p.is_uppercase() || next_lower),
        };
        match words.last_mut() {
            Some(word) if !starts => word.extend(c.to_lowercase()),
            _ => words.push(c.to_lowercase().collect()),
        }
    }
    words
}

/// The kind of block whose items a scan reads, and so what a function inside the block may be.
enum Place {
    Module,
    /// The body of an `impl`.
    Impl {
        implements_trait: bool,
        self_type: String,
    },
    /// The body of a trait, by its name.
    Trait(String),
    /// The body of a function.
    Body,
}

/// The attributes and qualifiers that precede an item.
#[derive(Default)]
struct Attributes {
    /// Whether one of them is `#[test]` or the test attribute of a crate, such as `#[tokio::test]`.
    test: bool,
    /// Whether the item mirrors a foreign name, by `#[repr(C)]`, `#[no_mangle]`, `extern` or an `allow` of a case lint.
    foreign: bool,
}

impl Attributes {
    /// Reads the attribute whose tokens are `inside` its square brackets.
    fn read(&mut self, inside: &[Token]) {
        let mut texts: Vec<&str> = inside.iter().map(|t| t.text).collect();
        // An unsafe attribute, such as `#[unsafe(no_mangle)]`, wraps the attribute that it marks.
        if texts.starts_with(&["unsafe", "("]) {
            texts = texts[2..texts.len().saturating_sub(1)].to_vec();
        }
        let path_end = texts.iter().position(|t| *t == "(" || *t == "=").unwrap_or(texts.len());
        self.test |= texts[..path_end].last() == Some(&"test");
        let foreign = ["no_mangle", "export_name", "link_name"].contains(&texts.first().copied().unwrap_or_default())
            || texts.first() == Some(&"repr") && texts.contains(&"C")
            || texts.first() == Some(&"allow")
                && texts
                    .iter()
                    .any(|t| ["non_snake_case", "non_camel_case_types", "non_upper_case_globals"].contains(t));
        self.foreign |= foreign;
    }
}

/// The kind of item that a name declares, and so the case of the name and the advice for it.
#[derive(Clone, Copy, PartialEq)]
enum Declaration {
    Type,
    Variant,
    Field,
    Constant,
    Static,
    Variable,
    Parameter,
    Module,
}

impl Declaration {
    fn noun(self) -> &'static str {
        match self {
            Declaration::Type => "type",
            Declaration::Variant => "variant",
            Declaration::Field => "field",
            Declaration::Constant => "constant",
            Declaration::Static => "static",
            Declaration::Variable => "variable",
            Declaration::Parameter => "parameter",
            Declaration::Module => "module",
        }
    }

    /// Whether `name` breaks the case that Rust gives this kind of name.
    fn breaks_case(self, name: &str) -> bool {
        match self {
            Declaration::Type | Declaration::Variant => {
                name.contains('_') || name.starts_with(|c: char| c.is_lowercase())
            }
            Declaration::Constant | Declaration::Static => name.chars().any(char::is_lowercase),
            _ => name.chars().any(char::is_uppercase),
        }
    }
}

/// A parameter of a function.
struct Parameter<'a> {
    /// The name that the pattern binds, or empty for a pattern that destructures.
    name: &'a str,
    /// The type as written, such as `&Token`.
    written: String,
    /// The tokens of the type, to tell whether the type uses a type parameter.
    type_tokens: Vec<&'a str>,
    /// The last segment of the path of the type, such as `Token` for `&mut crate::Token<'a>`, or `slice`.
    head: String,
    /// The type without references and pointers, if that is a single identifier.
    bare: Option<&'a str>,
}

/// The signature of a function.
struct Signature<'a> {
    name: &'a str,
    receiver: bool,
    parameters: Vec<Parameter<'a>>,
    /// The type parameters whose only bounds are [`MARKERS`] or lifetimes.
    any_types: Vec<&'a str>,
    /// Whether a type parameter is in the type of no parameter, so that a caller names it as in `size_of::<T>()`.
    names_type: bool,
    /// Whether the function returns an owned `Self` or type of the impl, even inside an `Option`, `Result` or `Box`.
    ///
    /// A borrowed one, as in `&'static Self`, is an instance that exists already, so it does not count.
    returns_self: bool,
    /// The head of the returned type inside any `Option`, `Result` or `Box`, or empty.
    returns: String,
}

impl Signature<'_> {
    /// Whether the function takes a type, or takes only values of any type after its receiver.
    fn takes_any_type(&self) -> bool {
        self.names_type
            || !self.any_types.is_empty()
                && self.parameters.iter().all(|p| p.bare.is_some_and(|b| self.any_types.contains(&b)))
    }

    /// Whether the words in `operand` each name a part of the name or the type of one parameter.
    fn describes_parameter(&self, operand: &[String]) -> bool {
        self.parameters.iter().any(|p| {
            let known: Vec<String> = words(p.name).into_iter().chain(words(&p.head)).collect();
            operand.iter().all(|w| known.contains(w))
        })
    }
}

/// The walk of the tokens of one file that collects each name that breaks the rule.
pub struct Scan<'a> {
    tokens: Vec<Token<'a>>,
    partners: Vec<usize>,
    line_starts: Vec<usize>,
    rule: &'static str,
    found: Vec<Found>,
}

impl<'a> Scan<'a> {
    /// Splits `code` from [`rust_code`] into the tokens of a scan that reports under `rule`.
    pub fn new(code: &'a str, rule: &'static str) -> Scan<'a> {
        let tokens = tokens(code);
        let partners = partners(&tokens);
        let newlines = memchr::memchr_iter(b'\n', code.as_bytes());
        let line_starts = std::iter::once(0).chain(newlines.map(|k| k + 1)).collect();
        Scan { tokens, partners, line_starts, rule, found: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    pub fn into_found(self) -> Vec<Found> {
        self.found
    }

    pub fn text(&self, k: usize) -> &'a str {
        self.tokens.get(k).map_or("", |t| t.text)
    }

    pub fn is_name(&self, k: usize) -> bool {
        self.text(k).starts_with(|c: char| c == '_' || c.is_alphabetic())
    }

    /// Matches the bracket at `k` to its partner, and returns `k` itself where the token is not a bracket.
    pub fn partner(&self, k: usize) -> usize {
        match self.partners.get(k) {
            Some(&p) if p != usize::MAX => p,
            _ => k,
        }
    }

    /// Finds the first token at or after `k` whose text is one of `stops`, outside brackets, or else `end`.
    pub fn find(&self, mut k: usize, end: usize, stops: &[&str]) -> usize {
        while k < end {
            let text = self.text(k);
            if stops.contains(&text) {
                return k;
            }
            k = if matches!(text, "(" | "[" | "{") { self.partner(k) + 1 } else { k + 1 };
        }
        end
    }

    /// Finds the `>` that closes the `<` at `k`, counting angle brackets outside other brackets.
    pub fn angle_close(&self, k: usize, end: usize) -> usize {
        let mut depth = 0;
        let mut i = k;
        while i < end {
            match self.text(i) {
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
                "(" | "[" | "{" => i = self.partner(i),
                ";" => return i,
                _ => {}
            }
            i += 1;
        }
        end
    }

    /// Splits the tokens from `start` to `end` at the commas outside brackets, angle brackets included.
    pub fn split(&self, start: usize, end: usize) -> Vec<(usize, usize)> {
        let mut parts = Vec::new();
        let (mut from, mut depth, mut k) = (start, 0i32, start);
        while k < end {
            match self.text(k) {
                "(" | "[" | "{" => k = self.partner(k),
                "<" => depth += 1,
                ">" => depth -= 1,
                "," if depth == 0 => {
                    parts.push((from, k));
                    from = k + 1;
                }
                _ => {}
            }
            k += 1;
        }
        if from < end {
            parts.push((from, end));
        }
        parts
    }

    fn line(&self, k: usize) -> usize {
        let at = self.tokens[k].at;
        self.line_starts.partition_point(|&start| start <= at)
    }

    pub fn report(&mut self, k: usize, message: String) {
        self.found.push((self.line(k), self.rule, message, true));
    }

    /// Reads the items or statements from `start` to `end` inside a block of `place`.
    ///
    /// The block is `foreign` where an enclosing item allows a case lint, so that its names may be copied ones.
    fn block(&mut self, start: usize, end: usize, place: &Place, mut foreign: bool) {
        let mut attributes = Attributes { foreign, ..Attributes::default() };
        let mut k = start;
        while k < end {
            let text = self.text(k);
            let next = self.text(k + 1);
            match text {
                "#" => {
                    let inner = next == "!";
                    let open = if inner { k + 2 } else { k + 1 };
                    if self.text(open) == "[" {
                        let close = self.partner(open);
                        let mut read = Attributes::default();
                        read.read(&self.tokens[open + 1..close.min(self.tokens.len())]);
                        if inner {
                            foreign |= read.foreign;
                            attributes.foreign |= read.foreign;
                        } else {
                            attributes.test |= read.test;
                            attributes.foreign |= read.foreign;
                        }
                        k = close + 1;
                    } else {
                        k += 1;
                    }
                    continue;
                }
                "pub" => {
                    k = if next == "(" { self.partner(k + 1) + 1 } else { k + 1 };
                    continue;
                }
                "unsafe" | "async" | "default" | "auto" | "safe" => {
                    k += 1;
                    continue;
                }
                "extern" if next == "{" => {
                    // A foreign block declares names that another language gave, so none of them is checked.
                    k = self.partner(k + 1) + 1;
                }
                "extern" if next == "crate" => k = self.find(k, end, &[";"]) + 1,
                "extern" => {
                    attributes.foreign = true;
                    k += 1;
                    continue;
                }
                "fn" if self.is_name(k + 1) => k = self.function(k, end, place, &attributes),
                "struct" | "union"
                    if self.is_name(k + 1) && matches!(self.text(k + 2), "{" | "<" | "(" | ";" | "where") =>
                {
                    k = self.structure(k, end, &attributes);
                }
                "enum" if self.is_name(k + 1) => k = self.enumeration(k, end, &attributes),
                "trait" if self.is_name(k + 1) => {
                    self.name(k + 1, Declaration::Type, attributes.foreign);
                    let open = self.find(k + 2, end, &["{", ";"]);
                    if self.text(open) == "{" {
                        let close = self.partner(open);
                        self.block(open + 1, close, &Place::Trait(next.to_string()), foreign);
                        k = close + 1;
                    } else {
                        k = open + 1;
                    }
                }
                "impl" => k = self.implementation(k, end, foreign),
                "type" if self.is_name(k + 1) => {
                    if !matches!(place, Place::Impl { implements_trait: true, .. }) {
                        self.name(k + 1, Declaration::Type, attributes.foreign);
                    }
                    k = self.find(k + 2, end, &[";"]) + 1;
                }
                "const" | "static" if next != "fn" && next != "unsafe" && next != "async" && next != "extern" => {
                    let at = if next == "mut" { k + 2 } else { k + 1 };
                    if self.is_name(at) && self.text(at + 1) == ":" {
                        if !matches!(place, Place::Impl { implements_trait: true, .. }) {
                            let declaration = if text == "const" { Declaration::Constant } else { Declaration::Static };
                            self.name(at, declaration, attributes.foreign);
                        }
                        k = self.find(at, end, &[";"]) + 1;
                    } else {
                        k += 1;
                    }
                }
                "mod" if self.is_name(k + 1) => {
                    self.name(k + 1, Declaration::Module, attributes.foreign);
                    if self.text(k + 2) == "{" {
                        let close = self.partner(k + 2);
                        self.block(k + 3, close, &Place::Module, attributes.foreign);
                        k = close + 1;
                    } else {
                        k += 2;
                    }
                }
                "use" => k = self.find(k, end, &[";"]) + 1,
                "let" if matches!(place, Place::Body) => {
                    let stop = self.find(k + 1, end, &["=", ";", ":", "else"]);
                    self.bindings(k + 1, stop, foreign);
                    k = stop;
                }
                "for" if matches!(place, Place::Body) && next != "<" => {
                    let stop = self.find(k + 1, end, &["in", "{", ";"]);
                    self.bindings(k + 1, stop, foreign);
                    k = stop;
                }
                "{" => {
                    let close = self.partner(k);
                    let inside = if matches!(place, Place::Body) { Place::Body } else { Place::Module };
                    self.block(k + 1, close, &inside, foreign);
                    k = close + 1;
                }
                _ if next == "!" && matches!(self.text(k + 2), "(" | "[" | "{") && self.is_name(k) => {
                    k = self.partner(k + 2) + 1;
                }
                _ if text == "macro_rules" && next == "!" => {
                    let open = self.find(k + 2, end, &["{", "(", "["]);
                    k = self.partner(open) + 1;
                }
                _ => k += 1,
            }
            attributes = Attributes { foreign, ..Attributes::default() };
        }
    }

    /// Reads the function whose `fn` is at `k`, checks the names of the function and the parameters, then reads the body.
    fn function(&mut self, k: usize, end: usize, place: &Place, attributes: &Attributes) -> usize {
        let name_at = k + 1;
        let mut i = k + 2;
        let generics = if self.text(i) == "<" {
            let close = self.angle_close(i, end);
            let range = (i + 1, close);
            i = close + 1;
            Some(range)
        } else {
            None
        };
        if self.text(i) != "(" {
            return i;
        }
        let params_close = self.partner(i);
        let params = (i + 1, params_close);
        i = params_close + 1;
        let returns = if self.text(i) == "->" {
            let stop = self.find(i + 1, end, &["{", ";", "where"]);
            let range = (i + 1, stop);
            i = stop;
            Some(range)
        } else {
            None
        };
        let clauses = if self.text(i) == "where" {
            let stop = self.find(i + 1, end, &["{", ";"]);
            let range = (i + 1, stop);
            i = stop;
            Some(range)
        } else {
            None
        };
        let (self_type, owner) = match place {
            Place::Impl { self_type, .. } => (Some(self_type.as_str()), Some(self_type.as_str())),
            Place::Trait(name) => (None, Some(name.as_str())),
            _ => (None, None),
        };
        let signature = self.signature(name_at, generics, params, returns, clauses, self_type);
        for parameter in &signature.parameters {
            if has_possessive(parameter.name)
                && let Some(at) = (params.0..params.1).find(|&p| self.text(p) == parameter.name)
            {
                self.name(at, Declaration::Parameter, attributes.foreign);
            }
        }
        let own_name = !matches!(place, Place::Impl { implements_trait: true, .. }) && !attributes.test;
        let foreign = attributes.foreign || signature.name.chars().any(char::is_uppercase);
        if own_name
            && !foreign
            && has_possessive(signature.name)
            && let Some(message) = function_advice(&signature, owner, self_type.is_some())
        {
            self.report(name_at, message);
        }
        if self.text(i) == "{" {
            let close = self.partner(i);
            self.block(i + 1, close, &Place::Body, attributes.foreign);
            i = close + 1;
        } else if self.text(i) == ";" {
            i += 1;
        }
        i
    }

    /// Reads the signature of the function whose name is at `name_at` from the ranges of its tokens.
    fn signature(
        &self,
        name_at: usize,
        generics: Option<(usize, usize)>,
        params: (usize, usize),
        returns: Option<(usize, usize)>,
        clauses: Option<(usize, usize)>,
        self_type: Option<&str>,
    ) -> Signature<'a> {
        let mut bounds: Vec<(&str, Vec<&str>)> = Vec::new();
        for (from, to) in generics.map(|(s, e)| self.split(s, e)).unwrap_or_default() {
            let first = self.text(from);
            if first.starts_with('\'') || first == "const" {
                continue;
            }
            let stop = (from..to).find(|&t| self.text(t) == "=").unwrap_or(to);
            let bound = if self.text(from + 1) == ":" { self.bound_heads(from + 2, stop) } else { Vec::new() };
            bounds.push((first, bound));
        }
        for (from, to) in clauses.map(|(s, e)| self.split(s, e)).unwrap_or_default() {
            if self.text(from + 1) == ":"
                && let Some(entry) = bounds.iter_mut().find(|(name, _)| *name == self.text(from))
            {
                entry.1.extend(self.bound_heads(from + 2, to));
            }
        }
        let any_types = bounds
            .iter()
            .filter(|(_, heads)| heads.iter().all(|h| h.starts_with('\'') || MARKERS.contains(h)))
            .map(|(name, _)| *name)
            .collect();
        let mut receiver = false;
        let mut parameters = Vec::new();
        for (mut from, to) in self.split(params.0, params.1) {
            while self.text(from) == "#" {
                from = self.partner(from + 1) + 1;
            }
            let colon = (from..to).find(|&t| self.text(t) == ":" && self.partner(t) == t).unwrap_or(to);
            let pattern: Vec<&str> = (from..colon)
                .map(|t| self.text(t))
                .filter(|t| !matches!(*t, "&" | "mut") && !t.starts_with('\''))
                .collect();
            if pattern == ["self"] {
                receiver = true;
                continue;
            }
            let name = if pattern.len() == 1 && self.is_name(from) { pattern[0] } else { "" };
            let type_tokens: Vec<&str> = (colon + 1..to).map(|t| self.text(t)).collect();
            parameters.push(Parameter {
                name,
                written: written(&type_tokens),
                head: head(&type_tokens),
                bare: bare(&type_tokens),
                type_tokens,
            });
        }
        let names_type = bounds.iter().any(|(name, _)| !parameters.iter().any(|p| p.type_tokens.contains(name)));
        let return_tokens: Vec<&str> = returns.map_or(Vec::new(), |(s, e)| (s..e).map(|t| self.text(t)).collect());
        let returns = returned(&return_tokens);
        let owned = !return_tokens.contains(&"&");
        let returns_self = owned && (returns == "Self" || Some(returns.as_str()) == self_type);
        Signature { name: self.text(name_at), receiver, parameters, any_types, names_type, returns_self, returns }
    }

    /// Lists the last segment of the path of each bound from `start` to `end`, as in `Any` for `?Sized + std::any::Any`.
    fn bound_heads(&self, start: usize, end: usize) -> Vec<&'a str> {
        let mut heads = Vec::new();
        let mut last = None;
        let mut k = start;
        while k < end {
            let text = self.text(k);
            match text {
                "+" => heads.extend(last.take()),
                "<" => k = self.angle_close(k, end),
                "(" | "[" => k = self.partner(k),
                _ if self.is_name(k) || text.starts_with('\'') => last = Some(text),
                _ => {}
            }
            k += 1;
        }
        heads.extend(last);
        heads
    }

    /// Checks the name at `k` of `declaration` unless it is `foreign` or breaks the case of `declaration`.
    fn name(&mut self, k: usize, declaration: Declaration, foreign: bool) {
        let name = self.text(k);
        if foreign || !has_possessive(name) || declaration.breaks_case(name) {
            return;
        }
        let generic = self.text(k + 1) == "<";
        if let Some(message) = name_advice(name, declaration, generic) {
            self.report(k, message);
        }
    }

    /// Checks each variable that the pattern from `start` to `end` binds.
    fn bindings(&mut self, start: usize, end: usize, foreign: bool) {
        for k in start..end {
            let text = self.text(k);
            let next = if k + 1 < end { self.text(k + 1) } else { "" };
            let binds = self.is_name(k)
                && text.starts_with(|c: char| c.is_lowercase() || c == '_')
                && !matches!(text, "mut" | "ref" | "box" | "_")
                && !matches!(next, "(" | "{" | "::" | "!" | ":")
                && (k == 0 || self.text(k - 1) != "::");
            if binds {
                self.name(k, Declaration::Variable, foreign);
            }
        }
    }

    /// Reads the struct or union whose keyword is at `k`, and checks its name and the names of its fields.
    fn structure(&mut self, k: usize, end: usize, attributes: &Attributes) -> usize {
        self.name(k + 1, Declaration::Type, attributes.foreign);
        let open = self.find(k + 2, end, &["{", "(", ";"]);
        match self.text(open) {
            "{" => {
                let close = self.partner(open);
                self.fields(open + 1, close, attributes.foreign);
                close + 1
            }
            "(" => self.find(self.partner(open), end, &[";"]) + 1,
            _ => open + 1,
        }
    }

    /// Checks the name of each field from `start` to `end` inside the braces of a struct or a variant.
    fn fields(&mut self, start: usize, end: usize, foreign: bool) {
        for (mut from, to) in self.split(start, end) {
            let mut read = Attributes::default();
            while self.text(from) == "#" {
                let close = self.partner(from + 1);
                read.read(&self.tokens[from + 2..close.min(self.tokens.len())]);
                from = close + 1;
            }
            if self.text(from) == "pub" {
                from = if self.text(from + 1) == "(" { self.partner(from + 1) + 1 } else { from + 1 };
            }
            if from < to && self.text(from + 1) == ":" {
                self.name(from, Declaration::Field, foreign || read.foreign);
            }
        }
    }

    /// Reads the enum whose `enum` is at `k`, and checks its name and the names of its variants and their fields.
    fn enumeration(&mut self, k: usize, end: usize, attributes: &Attributes) -> usize {
        self.name(k + 1, Declaration::Type, attributes.foreign);
        let open = self.find(k + 2, end, &["{", ";"]);
        if self.text(open) != "{" {
            return open + 1;
        }
        let close = self.partner(open);
        for (mut from, to) in self.split(open + 1, close) {
            let mut read = Attributes::default();
            while self.text(from) == "#" {
                let attribute_close = self.partner(from + 1);
                read.read(&self.tokens[from + 2..attribute_close.min(self.tokens.len())]);
                from = attribute_close + 1;
            }
            if from >= to {
                continue;
            }
            self.name(from, Declaration::Variant, attributes.foreign || read.foreign);
            if self.text(from + 1) == "{" {
                let fields_close = self.partner(from + 1);
                self.fields(from + 2, fields_close, attributes.foreign);
            }
        }
        close + 1
    }

    /// Reads the impl whose `impl` is at `k` and the items of its body.
    fn implementation(&mut self, k: usize, end: usize, foreign: bool) -> usize {
        let mut i = k + 1;
        if self.text(i) == "<" {
            i = self.angle_close(i, end) + 1;
        }
        let open = self.find(i, end, &["{", ";"]);
        if self.text(open) != "{" {
            return open + 1;
        }
        let header_end = self.find(i, open, &["where"]);
        let mut depth = 0i32;
        let mut target = i;
        let mut implements_trait = false;
        for t in i..header_end {
            match self.text(t) {
                "<" => depth += 1,
                ">" => depth -= 1,
                "for" if depth == 0 && self.text(t + 1) != "<" => {
                    implements_trait = true;
                    target = t + 1;
                }
                _ => {}
            }
        }
        let type_tokens: Vec<&str> = (target..header_end).map(|t| self.text(t)).collect();
        let place = Place::Impl { implements_trait, self_type: head(&type_tokens) };
        let close = self.partner(open);
        self.block(open + 1, close, &place, foreign);
        close + 1
    }
}

/// Joins `tokens` of a type as Rust would print it, such as `&mut Vec<u8>`.
pub fn written(tokens: &[&str]) -> String {
    let mut out = String::new();
    for (k, token) in tokens.iter().enumerate() {
        let word = |t: &str| t.starts_with(|c: char| c == '_' || c == '\'' || c.is_alphanumeric());
        if k > 0 && word(token) && word(tokens[k - 1]) || tokens.get(k.wrapping_sub(1)) == Some(&",") {
            out.push(' ');
        }
        out.push_str(token);
    }
    out
}

/// Reads `tokens` as a type and returns the last segment of its path past any reference, or `slice` for a slice.
fn head(tokens: &[&str]) -> String {
    let mut last = "";
    for (k, token) in tokens.iter().enumerate() {
        match *token {
            "&" | "*" | "mut" | "const" | "dyn" | "impl" => {}
            "[" if last.is_empty() => return if tokens.contains(&";") { "array" } else { "slice" }.to_string(),
            "<" | "(" | "[" | "+" | "," | ">" => break,
            _ if !token.starts_with(|c: char| c == '_' || c.is_alphabetic()) => {}
            _ if tokens.get(k + 1) == Some(&"::") => {}
            _ => last = token,
        }
    }
    last.to_string()
}

/// Reads `tokens` as a returned type and takes its head from inside any `Option`, `Result` or `Box`.
fn returned(tokens: &[&str]) -> String {
    let outer = head(tokens);
    match tokens.iter().position(|t| *t == "<") {
        Some(p) if ["Option", "Result", "Box"].contains(&outer.as_str()) => head(&tokens[p + 1..]),
        _ => outer,
    }
}

/// The words that a suggested name may not be, because Rust reserves them.
const KEYWORDS: &[&str] = &[
    "as", "break", "const", "crate", "dyn", "else", "enum", "extern", "fn", "for", "if", "impl", "in", "let", "loop",
    "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "type",
    "unsafe", "use", "where", "while", "async", "await", "gen", "try",
];

/// The single identifier that the type of `tokens` is once its references and pointers are taken off, if it is one.
fn bare<'a>(tokens: &[&'a str]) -> Option<&'a str> {
    let rest: Vec<&str> =
        tokens.iter().copied().filter(|t| !matches!(*t, "&" | "*" | "mut" | "const") && !t.starts_with('\'')).collect();
    match rest.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// Whether the "of" at `k` of `words` belongs to a term or a compound preposition instead of marking a possessor.
///
/// A final "of" after two or more words is allowed too, as in `is_prefix_of`, because those words say enough.
fn in_term(words: &[String], k: usize) -> bool {
    let Some(before) = k.checked_sub(1).map(|b| words[b].as_str()) else { return false };
    let last = k + 1 == words.len();
    PREPOSITIONS.contains(&before) || last && k >= 2 || !last && TERM_HEADS.contains(&singular(before).as_str())
}

/// Strips the plural ending from `word`, as in `powers` to `power` and `entries` to `entry`.
fn singular(word: &str) -> String {
    if word.len() <= 3 || word.ends_with("ss") || !word.ends_with('s') {
        return word.to_string();
    }
    if let Some(stem) = word.strip_suffix("ies") {
        return format!("{stem}y");
    }
    for ending in ["sses", "xes", "ches", "shes"] {
        if word.ends_with(ending) {
            return word[..word.len() - 2].to_string();
        }
    }
    word[..word.len() - 1].to_string()
}

/// Lists the indexes of the words of `words` that are "of" and are not part of a term or of a name in [`BUILTINS`].
fn possessive(words: &[String]) -> Vec<usize> {
    if BUILTINS.contains(&words.join("_").as_str()) {
        return Vec::new();
    }
    (0..words.len()).filter(|&k| words[k] == "of" && !in_term(words, k)).collect()
}

/// The case of a name, so that a suggested name is written in the same case.
#[derive(Clone, Copy)]
enum Case {
    Snake,
    Camel,
    Screaming,
}

impl Case {
    fn from_name(name: &str) -> Case {
        if !name.chars().any(char::is_lowercase) {
            Case::Screaming
        } else if name.starts_with(|c: char| c.is_uppercase()) {
            Case::Camel
        } else {
            Case::Snake
        }
    }

    fn join(self, words: &[String]) -> String {
        match self {
            Case::Snake => words.join("_"),
            Case::Screaming => words.join("_").to_uppercase(),
            Case::Camel => words
                .iter()
                .map(|w| {
                    let mut chars = w.chars();
                    chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
                })
                .collect(),
        }
    }
}

/// Rewrites the possessive "X of Y" at `k` of `words` as "Y X", or as "Y count" where X counts.
///
/// It returns `None` where the order is unclear.
///
/// - Y may start with a determiner, such as "the" in "name of the file", and no order fixes that.
/// - Y may be more than its last word, as in "border of left edge", whose words could go in more than one order.
/// - Y may be X again, as in "median of medians", a term that a swap would garble.
fn swapped(words: &[String], k: usize) -> Option<Vec<String>> {
    let (before, after) = (words[k - 1].as_str(), words[k + 1].as_str());
    let counts = COUNTS.contains(&before);
    if DETERMINERS.contains(&after) || !counts && (k + 2 != words.len() || singular(after) == before) {
        return None;
    }
    let pair = if counts { [singular(after), "count".to_string()] } else { [singular(after), before.to_string()] };
    Some(words[..k - 1].iter().cloned().chain(pair).chain(words[k + 2..].iter().cloned()).collect())
}

/// The advice for the phrase "X of Y" in `name` whose possessive "of" is `words[k]`.
fn inner_advice(name: &str, words: &[String], k: usize) -> String {
    let (before, after) = (words[k - 1].as_str(), words[k + 1].as_str());
    match swapped(words, k) {
        Some(better) if COUNTS.contains(&before) => {
            format!("`{name}` counts with \"{before} of\" and could be `{}`", Case::from_name(name).join(&better))
        }
        Some(better) => {
            format!("`{name}` puts its possessor after \"of\" and could be `{}`", Case::from_name(name).join(&better))
        }
        None if DETERMINERS.contains(&after) => {
            format!("`{name}` names a part \"of {after}\" and could be named for its contents")
        }
        None => format!("`{name}` puts its possessor after \"of\" and could put the possessor first"),
    }
}

/// The advice for the function of `signature`, or `None` where its "of" is allowed.
///
/// The function is inside the impl or the trait `owner`, if any, and `concrete` says which. A function of a
/// trait returns `Self`, and a conversion trait cannot name `Self`, so only an impl is advised to implement `From`.
fn function_advice(signature: &Signature, owner: Option<&str>, concrete: bool) -> Option<String> {
    let name = signature.name;
    let parts = words(name);
    let marks = possessive(&parts);
    if marks.is_empty() || signature.takes_any_type() {
        return None;
    }
    // Next to the receiver, an operand may be marked by "of" at the end, or by words after "of" that name a parameter.
    let operand = |k: usize| k + 1 == parts.len() || signature.describes_parameter(&parts[k + 1..]);
    let unexplained: Vec<usize> = match signature.receiver && !signature.parameters.is_empty() {
        true => marks.into_iter().filter(|&k| !operand(k)).collect(),
        false => marks,
    };
    let &k = unexplained.first()?;
    let result_type = if concrete { owner.unwrap_or("Self") } else { "Self" };
    let first = signature.parameters.first();
    // A name that is short or unused says less than the type, as `e` does next to `Expr`.
    let first_name =
        first.map(|p| if p.name.len() < 3 || p.name.starts_with('_') { snake(&p.head) } else { p.name.to_string() });
    let path = match owner {
        Some(t) => format!("{t}::{name}"),
        None => name.to_string(),
    };
    let message = if parts.len() == 1 {
        match (signature.receiver, signature.returns_self && owner.is_some(), first) {
            (false, true, Some(p)) if signature.parameters.len() == 1 && concrete => format!(
                "`{path}` returns a `{result_type}` and could be `impl From<{}> for {result_type}` or `from_{}`",
                p.written,
                first_name.unwrap_or_default()
            ),
            (false, true, Some(_)) if signature.parameters.len() == 1 => {
                format!("`{path}` returns a `{result_type}` and could be `from_{}`", first_name.unwrap_or_default())
            }
            (false, true, _) => format!("`{path}` returns a `{result_type}` and could be a constructor such as `new`"),
            (false, false, Some(p)) => {
                format!("`{path}` names only a relation and could be a method of `{}` named for its result", p.head)
            }
            _ => format!("`{path}` names only a relation and could be named for its result"),
        }
    } else if k == 0 {
        let rest = parts[1..].join("_");
        match (signature.receiver, signature.returns_self) {
            (false, true) => format!("`{path}` returns a `{result_type}` and could be `from_{rest}`"),
            (true, true) => format!("`{path}` returns a `{result_type}` and could be `with_{rest}`"),
            _ => format!("`{path}` starts with \"of\" and could be named for its result"),
        }
    } else if k + 1 == parts.len() {
        let thing = parts[..k].join("_");
        let names_return_type = snake(&signature.returns) == thing && signature.parameters.len() > 1;
        match (signature.receiver, first_name) {
            (true, _) if KEYWORDS.contains(&thing.as_str()) => {
                format!("`{path}` marks its receiver with \"of\" and could be named for its result")
            }
            (true, _) => format!("`{path}` marks its receiver with \"of\" and could be `{thing}`"),
            (false, Some(_)) if names_return_type => format!(
                "`{path}` returns a `{}` and could be a constructor such as `{}::from_…`",
                signature.returns, signature.returns
            ),
            (false, Some(param)) => {
                let more = if signature.parameters.len() > 1 { "…" } else { "" };
                format!("`{path}` marks its possessor `{param}` with \"of\" and could be `{param}.{thing}({more})`")
            }
            (false, None) => format!("`{path}` marks a possessor that it does not take and could be `{thing}`"),
        }
    } else {
        inner_advice(name, &parts, k)
    };
    Some(message)
}

/// Advises how to rename `name` of a declaration other than a function, or returns `None`.
///
/// The name is `generic` where a `<` follows it. The result is `None` where "of" in the name does not mark a possessor.
fn name_advice(name: &str, declaration: Declaration, generic: bool) -> Option<String> {
    let parts = words(name);
    let &k = possessive(&parts).first()?;
    let case = Case::from_name(name);
    let noun = declaration.noun();
    let rest = if k == 0 { &parts[1..] } else { &parts[..k] };
    let message = if parts.len() == 1 || rest.len() == 1 && KEYWORDS.contains(&rest[0].as_str()) {
        format!("the {noun} `{name}` names only a relation and could be named for its contents")
    } else if k == 0 {
        format!("the {noun} `{name}` starts with \"of\" and could be `{}`", case.join(&parts[1..]))
    } else if k + 1 == parts.len() && declaration == Declaration::Type && generic {
        let thing = case.join(&parts[..k]);
        format!("`{name}<…>` repeats its parameter with \"Of\" and could be `{thing}<…>`")
    } else if k + 1 == parts.len() {
        format!("the {noun} `{name}` marks a possessor with \"of\" and could be `{}`", case.join(&parts[..k]))
    } else {
        inner_advice(name, &parts, k)
    };
    Some(message)
}

/// Writes the type name `name` in snake case, as in `Token` to `token`.
fn snake(name: &str) -> String {
    words(name).join("_")
}
