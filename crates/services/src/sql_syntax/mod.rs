//! SQL syntax for the native query editor: the colours of a script and the
//! keyword completion at the cursor.
//!
//! A port of the tokenizer and keyword completion of CodeMirror's
//! `@codemirror/lang-sql` 6.10.0, with the PostgreSQL, MySQL and MariaDB
//! dialects the Tauri editor used (`sql({ dialect, upperCaseKeywords: true })`),
//! and of that editor's highlight style. Offsets are UTF-16 code units, as in
//! CodeMirror and in the native text views.

mod words;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;
use varve_core::Engine;

/// The SQL dialect of an engine. Redis has none: its console has its own syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// lang-sql's `PostgreSQL`.
    Postgres,
    /// lang-sql's `MySQL`.
    Mysql,
    /// lang-sql's `MariaSQL`.
    Mariadb,
}

impl Dialect {
    /// The dialect of `engine`, `None` for Redis.
    #[must_use]
    pub fn for_engine(engine: Engine) -> Option<Self> {
        match engine {
            Engine::Postgres => Some(Self::Postgres),
            Engine::Mysql => Some(Self::Mysql),
            Engine::Mariadb => Some(Self::Mariadb),
            Engine::Redis => None,
        }
    }

    fn spec(self) -> &'static Spec {
        static POSTGRES: OnceLock<Spec> = OnceLock::new();
        static MYSQL: OnceLock<Spec> = OnceLock::new();
        static MARIADB: OnceLock<Spec> = OnceLock::new();
        match self {
            Self::Postgres => POSTGRES.get_or_init(|| Spec {
                hash_comments: false,
                space_after_dashes: false,
                double_quoted_strings: false,
                double_dollar_quoted_strings: true,
                unquoted_bit_literals: false,
                operator_chars: "+-*/<>=~!@#%^&|`?",
                special_var: "",
                identifier_quotes: "\"",
                words: word_map(
                    words::POSTGRES_KEYWORDS,
                    words::POSTGRES_TYPES,
                    words::POSTGRES_BUILTINS,
                ),
            }),
            Self::Mysql => MYSQL.get_or_init(|| {
                mysql_spec(
                    words::MYSQL_KEYWORDS,
                    words::MYSQL_TYPES,
                    words::MYSQL_BUILTINS,
                )
            }),
            Self::Mariadb => MARIADB.get_or_init(|| {
                mysql_spec(
                    words::MARIADB_KEYWORDS,
                    words::MARIADB_TYPES,
                    words::MARIADB_BUILTINS,
                )
            }),
        }
    }
}

/// The options of a lang-sql dialect that the three dialects set differently.
/// The others are the same for all three: no backslash escapes, no `//`
/// comments, no bits as bytes, no PL/SQL quoting, and charset casts
/// (`N'..'`, `_utf8'..'`) on.
struct Spec {
    hash_comments: bool,
    space_after_dashes: bool,
    double_quoted_strings: bool,
    double_dollar_quoted_strings: bool,
    unquoted_bit_literals: bool,
    operator_chars: &'static str,
    special_var: &'static str,
    identifier_quotes: &'static str,
    /// Every word of the dialect, lowercase, with what it is.
    words: HashMap<&'static str, Word>,
}

fn mysql_spec(
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    builtins: &'static [&'static str],
) -> Spec {
    Spec {
        hash_comments: true,
        space_after_dashes: true,
        double_quoted_strings: true,
        double_dollar_quoted_strings: false,
        unquoted_bit_literals: true,
        operator_chars: "*+-%<>!=&|^",
        special_var: "@?",
        identifier_quotes: "`",
        words: word_map(keywords, types, builtins),
    }
}

/// What a word of the dialect is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    Keyword,
    Type,
    Builtin,
    Bool,
    Null,
}

fn word_map(
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    builtins: &'static [&'static str],
) -> HashMap<&'static str, Word> {
    // In lang-sql's order: a later list wins for a word in two lists.
    let mut map = HashMap::new();
    map.insert("true", Word::Bool);
    map.insert("false", Word::Bool);
    map.insert("null", Word::Null);
    map.insert("unknown", Word::Null);
    map.extend(keywords.iter().map(|word| (*word, Word::Keyword)));
    map.extend(types.iter().map(|word| (*word, Word::Type)));
    map.extend(builtins.iter().map(|word| (*word, Word::Builtin)));
    map
}

/// A token of lang-sql's tokenizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Space,
    LineComment,
    BlockComment,
    String,
    Number,
    Bool,
    Null,
    Bracket,
    Semi,
    Dot,
    Operator,
    Punctuation,
    SpecialVar,
    Identifier,
    QuotedIdentifier,
    Keyword,
    Type,
    Bits,
    Builtin,
    /// A character the tokenizer does not take (a letter outside ASCII, a
    /// stray `\`): CodeMirror leaves it unstyled.
    Other,
}

/// How the editor draws a token, as the Tauri editor's highlight style did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    /// Keywords, types and builtins.
    Keyword,
    /// Strings and quoted identifiers.
    String,
    /// Numbers, bit literals, `true`, `false`, `null` and `unknown`.
    Number,
    /// Line and block comments, in italics.
    Comment,
}

impl Style {
    fn of(token: Token) -> Option<Self> {
        match token {
            Token::Keyword | Token::Type | Token::Builtin => Some(Self::Keyword),
            Token::String | Token::QuotedIdentifier => Some(Self::String),
            Token::Number | Token::Bits | Token::Bool | Token::Null => Some(Self::Number),
            Token::LineComment | Token::BlockComment => Some(Self::Comment),
            _ => None,
        }
    }

    /// The number the editor reads in a flat span list.
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            Self::Keyword => 0,
            Self::String => 1,
            Self::Number => 2,
            Self::Comment => 3,
        }
    }
}

/// A coloured stretch of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Start, in UTF-16 code units.
    pub start: u32,
    /// Length, in UTF-16 code units.
    pub length: u32,
    /// How it is drawn.
    pub style: Style,
}

/// The coloured stretches of `text`, in order. Unstyled tokens (names,
/// operators, punctuation, space) are not listed.
#[must_use]
pub fn highlight(text: &str, dialect: Dialect) -> Vec<Span> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut spans: Vec<Span> = Vec::new();
    for (token, start, end) in Lexer::new(&units, dialect.spec()) {
        let Some(style) = Style::of(token) else {
            continue;
        };
        let (start, end) = (offset(start), offset(end));
        spans.push(Span {
            start,
            length: end - start,
            style,
        });
    }
    spans
}

/// The keywords to offer at the cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Completion {
    /// Start of the text the chosen word replaces, in UTF-16 code units.
    pub from: u32,
    /// End of that text: the cursor.
    pub to: u32,
    /// The words, in upper case, best match first.
    pub words: Vec<String>,
}

/// Where the completion at `cursor` starts, as lang-sql's keyword source
/// answers before any filtering: `None` when it offers nothing there.
fn completion_start(
    units: &[u16],
    dialect: Dialect,
    cursor: usize,
    explicit: bool,
) -> Option<usize> {
    // The token that ends at or runs over the cursor, as CodeMirror's
    // `resolveInner(pos, -1)`: a token that starts at the cursor does not count.
    for (token, start, end) in Lexer::new(units, dialect.spec()) {
        if start >= cursor {
            break;
        }
        if end < cursor {
            continue;
        }
        if matches!(
            token,
            Token::String
                | Token::QuotedIdentifier
                | Token::LineComment
                | Token::BlockComment
                | Token::Dot
        ) {
            return None;
        }
        break;
    }
    let from = units[..cursor]
        .iter()
        .rposition(|&unit| !is_word_unit(unit))
        .map_or(0, |at| at + 1);
    (from < cursor || explicit).then_some(from)
}

/// The keyword completion at `cursor` (UTF-16 code units). As in lang-sql:
/// none inside or right after a string, quoted identifier or comment, nor
/// right after a `.`; otherwise the dialect's words that match the word before the
/// cursor. With no word there, only an `explicit` request (the user asked
/// for completion) lists every word.
#[must_use]
pub fn complete(text: &str, dialect: Dialect, cursor: u32, explicit: bool) -> Option<Completion> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let cursor = (cursor as usize).min(units.len());
    let from = completion_start(&units, dialect, cursor, explicit)?;
    let typed = String::from_utf16_lossy(&units[from..cursor]).to_lowercase();
    let mut matches: Vec<(u8, &str)> = dialect
        .spec()
        .words
        .keys()
        .filter_map(|word| rank(&typed, word).map(|tier| (tier, *word)))
        .collect();
    if matches.is_empty() {
        return None;
    }
    matches.sort_unstable();
    Some(Completion {
        from: offset(from),
        to: offset(cursor),
        words: matches
            .into_iter()
            .map(|(_, word)| word.to_uppercase())
            .collect(),
    })
}

/// How well `word` matches what was typed, lower is better, as CodeMirror's
/// fuzzy matcher orders them: a prefix, then the starts of the word's parts
/// (`cd` for `current_date`), then a stretch inside the word, then the
/// letters in order. `None` when the letters are not all there in order.
fn rank(typed: &str, word: &str) -> Option<u8> {
    if typed.is_empty() || word.starts_with(typed) {
        return Some(0);
    }
    let initials: String = word
        .split('_')
        .filter_map(|part| part.chars().next())
        .collect();
    if initials.starts_with(typed) {
        return Some(1);
    }
    if word.contains(typed) {
        return Some(2);
    }
    let mut letters = word.chars();
    typed
        .chars()
        .all(|wanted| letters.any(|letter| letter == wanted))
        .then_some(3)
}

fn offset(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

const NEWLINE: u16 = b'\n' as u16;
const SPACE: u16 = b' ' as u16;
const QUOTE: u16 = b'\'' as u16;
const DOUBLE_QUOTE: u16 = b'"' as u16;
const BACKTICK: u16 = b'`' as u16;
const DOLLAR: u16 = b'$' as u16;
const STAR: u16 = b'*' as u16;
const SLASH: u16 = b'/' as u16;
const DASH: u16 = b'-' as u16;
const DOT: u16 = b'.' as u16;

fn ascii(unit: u16) -> Option<u8> {
    u8::try_from(unit).ok().filter(u8::is_ascii)
}

/// lang-sql's `isAlpha`: ASCII letters and digits.
fn is_alnum(unit: u16) -> bool {
    ascii(unit).is_some_and(|byte| byte.is_ascii_alphanumeric())
}

fn is_word_unit(unit: u16) -> bool {
    unit == u16::from(b'_') || is_alnum(unit)
}

fn is_digit(unit: u16) -> bool {
    ascii(unit).is_some_and(|byte| byte.is_ascii_digit())
}

fn in_set(unit: u16, set: &str) -> bool {
    ascii(unit).is_some_and(|byte| set.as_bytes().contains(&byte))
}

fn is_space(unit: u16) -> bool {
    in_set(unit, " \t\r\n")
}

/// lang-sql's external tokenizer over UTF-16 code units: yields each token
/// with its start and end.
struct Lexer<'a> {
    units: &'a [u16],
    spec: &'a Spec,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(units: &'a [u16], spec: &'a Spec) -> Self {
        Self {
            units,
            spec,
            pos: 0,
        }
    }

    fn peek(&self, ahead: usize) -> Option<u16> {
        self.units.get(self.pos + ahead).copied()
    }

    fn next_is(&self, unit: u16) -> bool {
        self.peek(0) == Some(unit)
    }

    fn advance(&mut self) {
        self.pos = (self.pos + 1).min(self.units.len());
    }

    fn read_literal(&mut self, end_quote: u16, backslash_escapes: bool) {
        let mut escaped = false;
        while let Some(unit) = self.peek(0) {
            if unit == end_quote && !escaped {
                self.advance();
                return;
            }
            escaped = backslash_escapes && !escaped && unit == u16::from(b'\\');
            self.advance();
        }
    }

    fn read_double_dollar_literal(&mut self, tag: &[u16]) {
        'scan: while let Some(unit) = self.peek(0) {
            if unit == DOLLAR {
                self.advance();
                for &wanted in tag {
                    if self.peek(0) != Some(wanted) {
                        continue 'scan;
                    }
                    self.advance();
                }
                if self.next_is(DOLLAR) {
                    self.advance();
                    return;
                }
            } else {
                self.advance();
            }
        }
    }

    fn read_word(&mut self) {
        while self.peek(0).is_some_and(is_word_unit) {
            self.advance();
        }
    }

    fn read_word_or_quoted(&mut self) {
        match self.peek(0) {
            Some(quote @ (QUOTE | DOUBLE_QUOTE | BACKTICK)) => {
                self.advance();
                self.read_literal(quote, false);
            }
            _ => self.read_word(),
        }
    }

    fn read_bits(&mut self, end_quote: Option<u16>) {
        while matches!(self.peek(0), Some(unit) if unit == u16::from(b'0') || unit == u16::from(b'1'))
        {
            self.advance();
        }
        if let Some(quote) = end_quote
            && self.next_is(quote)
        {
            self.advance();
        }
    }

    fn read_number(&mut self, mut saw_dot: bool) {
        while let Some(unit) = self.peek(0) {
            if unit == DOT {
                if saw_dot {
                    break;
                }
                saw_dot = true;
            } else if !is_digit(unit) {
                break;
            }
            self.advance();
        }
        if matches!(self.peek(0), Some(unit) if unit == u16::from(b'e') || unit == u16::from(b'E'))
        {
            self.advance();
            if matches!(self.peek(0), Some(unit) if unit == u16::from(b'+') || unit == DASH) {
                self.advance();
            }
            while self.peek(0).is_some_and(is_digit) {
                self.advance();
            }
        }
    }

    fn eol(&mut self) {
        while self.peek(0).is_some_and(|unit| unit != NEWLINE) {
            self.advance();
        }
    }

    /// The token that starts at `self.pos`, after its first unit `next` was taken.
    #[allow(clippy::too_many_lines)] // One branch per rule of lang-sql's tokenizer, in its order.
    fn token(&mut self, start: usize, next: u16) -> Token {
        let d = self.spec;
        let is = |byte: u8| next == u16::from(byte);
        if is_space(next) {
            while self.peek(0).is_some_and(is_space) {
                self.advance();
            }
            return Token::Space;
        }
        if is(b'$') && d.double_dollar_quoted_strings {
            let tag_start = self.pos;
            self.read_word();
            let tag_end = self.pos;
            if self.next_is(DOLLAR) {
                self.advance();
                let tag = self.units[tag_start..tag_end].to_vec();
                self.read_double_dollar_literal(&tag);
                return Token::String;
            }
            // lang-sql takes nothing here: the `$` stands alone and the word after it is read again.
            self.pos = start + 1;
            return Token::Other;
        }
        if is(b'\'') || (is(b'"') && d.double_quoted_strings) {
            self.read_literal(next, false);
            return Token::String;
        }
        if is(b'#') && d.hash_comments {
            self.eol();
            return Token::LineComment;
        }
        if is(b'-') && self.next_is(DASH) && (!d.space_after_dashes || self.peek(1) == Some(SPACE))
        {
            self.eol();
            return Token::LineComment;
        }
        if is(b'/') && self.next_is(STAR) {
            self.advance();
            let mut depth = 1;
            while let Some(current) = self.peek(0) {
                self.advance();
                if current == STAR && self.next_is(SLASH) {
                    depth -= 1;
                    self.advance();
                    if depth == 0 {
                        break;
                    }
                } else if current == SLASH && self.next_is(STAR) {
                    depth += 1;
                    self.advance();
                }
            }
            return Token::BlockComment;
        }
        if (is(b'e') || is(b'E')) && self.next_is(QUOTE) {
            self.advance();
            self.read_literal(QUOTE, true);
            return Token::String;
        }
        if (is(b'n') || is(b'N')) && self.next_is(QUOTE) {
            // Charset casts are on in all three dialects.
            self.advance();
            self.read_literal(QUOTE, false);
            return Token::String;
        }
        if is(b'_') {
            // `_utf8mb4'..'`: a charset cast; otherwise lang-sql has taken the letters and nothing more.
            let mut taken = 0;
            loop {
                if self.next_is(QUOTE) && taken > 1 {
                    self.advance();
                    self.read_literal(QUOTE, false);
                    return Token::String;
                }
                if !self.peek(0).is_some_and(is_alnum) {
                    break;
                }
                self.advance();
                taken += 1;
            }
            // No token was accepted: CodeMirror starts again after the `_`.
            self.pos = start + 1;
            return Token::Other;
        }
        if in_set(next, d.identifier_quotes) {
            self.read_literal(next, false);
            return Token::QuotedIdentifier;
        }
        if in_set(next, "(){}[]") {
            return Token::Bracket;
        }
        if is(b';') {
            return Token::Semi;
        }
        if d.unquoted_bit_literals && is(b'0') && self.next_is(u16::from(b'b')) {
            self.advance();
            self.read_bits(None);
            return Token::Bits;
        }
        if (is(b'b') || is(b'B')) && (self.next_is(QUOTE) || self.next_is(DOUBLE_QUOTE)) {
            let quote = self.peek(0);
            self.advance();
            self.read_bits(quote);
            return Token::Bits;
        }
        if (is(b'0') && (self.next_is(u16::from(b'x')) || self.next_is(u16::from(b'X'))))
            || ((is(b'x') || is(b'X')) && self.next_is(QUOTE))
        {
            let quoted = self.next_is(QUOTE);
            self.advance();
            while self
                .peek(0)
                .is_some_and(|unit| ascii(unit).is_some_and(|byte| byte.is_ascii_hexdigit()))
            {
                self.advance();
            }
            if quoted && self.next_is(QUOTE) {
                self.advance();
            }
            return Token::Number;
        }
        if is(b'.') && self.peek(0).is_some_and(is_digit) {
            self.read_number(true);
            return Token::Number;
        }
        if is(b'.') {
            return Token::Dot;
        }
        if is_digit(next) {
            self.read_number(false);
            return Token::Number;
        }
        if in_set(next, d.operator_chars) {
            while self
                .peek(0)
                .is_some_and(|unit| in_set(unit, d.operator_chars))
            {
                self.advance();
            }
            return Token::Operator;
        }
        if in_set(next, d.special_var) {
            if self.next_is(next) {
                self.advance();
            }
            self.read_word_or_quoted();
            return Token::SpecialVar;
        }
        if is(b':') || is(b',') {
            return Token::Punctuation;
        }
        if is_alnum(next) {
            self.read_word();
            let word = String::from_utf16_lossy(&self.units[start..self.pos]).to_lowercase();
            let qualified = self.next_is(DOT) || (start > 0 && self.units[start - 1] == DOT);
            if qualified {
                return Token::Identifier;
            }
            return match d.words.get(word.as_str()) {
                Some(Word::Keyword) => Token::Keyword,
                Some(Word::Type) => Token::Type,
                Some(Word::Builtin) => Token::Builtin,
                Some(Word::Bool) => Token::Bool,
                Some(Word::Null) => Token::Null,
                None => Token::Identifier,
            };
        }
        Token::Other
    }
}

impl Iterator for Lexer<'_> {
    type Item = (Token, usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.pos;
        let next = self.peek(0)?;
        self.advance();
        let token = self.token(start, next);
        Some((token, start, self.pos))
    }
}

/// Every word of the dialect in upper case, sorted: what an explicit
/// completion with nothing typed offers.
#[must_use]
pub fn words(dialect: Dialect) -> Vec<String> {
    let mut words: Vec<String> = dialect
        .spec()
        .words
        .keys()
        .map(|word| word.to_uppercase())
        .collect();
    words.sort_unstable();
    words
}

#[cfg(test)]
mod tests;
