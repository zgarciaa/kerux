//! The line index of a response body: how a body is shown pretty-printed
//! without making a second, pretty-printed copy of it.
//!
//! The body is kept once, as bytes. Indexing it records one [`Line`] per
//! line of the pretty-printed output: the offset in the body where the line
//! starts and its indent depth (8 bytes per line). A visible line is
//! rendered on demand from the body and its entry ([`LineIndex::render`]),
//! so only the lines on screen ever exist as text.
//!
//! The output follows the usual two-space layout (`JSON.stringify(v, null,
//! 2)`, serde_json's pretty printer): one member or element per line, a
//! space after `:`, and empty `{}` / `[]` on one line. Strings are shown as
//! they are written in the body, escapes included.
//!
//! [`JsonIndexer`] works on chunks, so a body can be indexed a piece at a
//! time on a background thread while the first lines are already shown
//! ([`Formatter`]). It keeps an explicit stack, never recursion, so nesting
//! depth costs one byte per level. It validates the JSON as it goes; a body
//! that is not JSON is shown as its own lines instead ([`LineIndex::raw`]).

use std::fmt;
use std::ops::Range;

/// Spaces per indent level.
pub const INDENT: usize = 2;

/// Bytes indexed per [`Formatter::step`] after the first one.
pub const CHUNK_BYTES: usize = 1024 * 1024;

/// Bytes indexed by the first [`Formatter::step`]: small, so the first
/// lines show quickly.
pub const FIRST_CHUNK_BYTES: usize = 64 * 1024;

/// One line of the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// Offset in the body of the line's first byte. The line ends where the
    /// next one starts (or at the end of the body).
    pub offset: u32,
    /// Indent level; always 0 in a raw index.
    pub depth: u32,
}

/// How the lines of an index were found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The body is JSON, shown pretty-printed.
    Pretty,
    /// The body is shown as it is, split at `\n`.
    Raw,
}

/// The body is not valid JSON: the first byte where that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidJson {
    pub offset: u64,
}

impl fmt::Display for InvalidJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid JSON at byte {}", self.offset)
    }
}

impl std::error::Error for InvalidJson {}

/// What a highlighted range of a rendered line holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// A member name (a string followed by `:`).
    Key,
    String,
    Number,
    /// `true`, `false` or `null`.
    Literal,
    /// `{ } [ ] , :`
    Punctuation,
}

/// A line as text, ready to lay out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderedLine {
    /// Indent included.
    pub text: String,
    /// Byte ranges of `text`, in order, not overlapping. Empty when the line
    /// is not valid UTF-8 (it is then decoded lossily) or the index is raw.
    pub spans: Vec<(Range<usize>, TokenKind)>,
    /// The line was longer than the limit given to `render` and was cut.
    pub truncated: bool,
}

/// The lines of a body. It does not hold the body: the caller keeps it and
/// passes it to [`render`](Self::render).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineIndex {
    layout: Layout,
    lines: Vec<Line>,
    complete: bool,
}

impl LineIndex {
    /// An empty pretty index, to be filled with [`extend`](Self::extend) as
    /// a [`Formatter`] produces lines.
    pub fn pretty_in_progress() -> Self {
        LineIndex {
            layout: Layout::Pretty,
            lines: Vec::new(),
            complete: false,
        }
    }

    /// Indexes a whole JSON body at once.
    pub fn pretty(body: &[u8]) -> Result<Self, InvalidJson> {
        let mut lines = Vec::new();
        let mut indexer = JsonIndexer::new();
        indexer.feed(body, &mut lines)?;
        indexer.finish()?;
        Ok(LineIndex {
            layout: Layout::Pretty,
            lines,
            complete: true,
        })
    }

    /// Indexes a body as text: a line starts at offset 0 and after every
    /// `\n` (a final `\n` does not start an empty line). An empty body has no
    /// lines. Only the first 4 GiB are indexed (offsets are `u32`).
    pub fn raw(body: &[u8]) -> Self {
        let body = &body[..body.len().min(u32::MAX as usize)];
        let mut lines = Vec::new();
        if !body.is_empty() {
            lines.push(Line {
                offset: 0,
                depth: 0,
            });
        }
        for (i, &b) in body.iter().enumerate() {
            if b == b'\n' && i + 1 < body.len() {
                lines.push(Line {
                    offset: (i + 1) as u32,
                    depth: 0,
                });
            }
        }
        LineIndex {
            layout: Layout::Raw,
            lines,
            complete: true,
        }
    }

    /// Pretty if the body is JSON, raw otherwise.
    pub fn build(body: &[u8]) -> Self {
        LineIndex::pretty(body).unwrap_or_else(|_| LineIndex::raw(body))
    }

    /// Appends lines produced by a [`Formatter`].
    pub fn extend(&mut self, lines: &[Line]) {
        self.lines.extend_from_slice(lines);
    }

    /// Marks the index as complete: the body has been indexed to its end.
    pub fn complete(&mut self) {
        self.complete = true;
        self.lines.shrink_to_fit();
    }

    pub fn is_complete(&self) -> bool {
        self.complete
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Lines that can be rendered. While the index is in progress the last
    /// line found so far is left out: where it ends is not known yet.
    pub fn visible_len(&self) -> usize {
        if self.complete {
            self.lines.len()
        } else {
            self.lines.len().saturating_sub(1)
        }
    }

    /// Bytes of `body` that line `i` covers, trailing whitespace included.
    pub fn line_range(&self, body: &[u8], i: usize) -> Range<usize> {
        let start = self.lines[i].offset as usize;
        let end = self
            .lines
            .get(i + 1)
            .map_or(body.len(), |next| next.offset as usize);
        start..end
    }

    /// Renders line `i` (below [`visible_len`](Self::visible_len)) of
    /// `body`, the body this index was built from. At most `max_bytes` of
    /// text come out (indent included); a longer line is cut at a character
    /// boundary and flagged.
    pub fn render(&self, body: &[u8], i: usize, max_bytes: usize) -> RenderedLine {
        let src = &body[self.line_range(body, i)];
        match self.layout {
            Layout::Pretty => render_pretty(src, self.lines[i].depth, max_bytes),
            Layout::Raw => render_raw(src, max_bytes),
        }
    }
}

/// Indexes a body a chunk at a time: the first step covers
/// [`FIRST_CHUNK_BYTES`], every later one [`CHUNK_BYTES`].
#[derive(Clone, Debug)]
pub struct Formatter {
    indexer: JsonIndexer,
    pos: usize,
    chunk: usize,
}

/// What a [`Formatter::step`] reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// More of the body is left.
    More,
    /// The body is indexed to its end and is valid JSON.
    Done,
    /// The body is not JSON; index it with [`LineIndex::raw`] instead.
    Invalid(InvalidJson),
}

impl Default for Formatter {
    fn default() -> Self {
        Formatter::new()
    }
}

impl Formatter {
    pub fn new() -> Self {
        Formatter {
            indexer: JsonIndexer::new(),
            pos: 0,
            chunk: FIRST_CHUNK_BYTES,
        }
    }

    /// Indexes the next chunk of `body` (the same body on every call),
    /// appending the lines it finds to `out`.
    pub fn step(&mut self, body: &[u8], out: &mut Vec<Line>) -> Step {
        let end = self.pos.saturating_add(self.chunk).min(body.len());
        if let Err(err) = self.indexer.feed(&body[self.pos..end], out) {
            return Step::Invalid(err);
        }
        self.pos = end;
        self.chunk = CHUNK_BYTES;
        if end < body.len() {
            return Step::More;
        }
        match self.indexer.finish() {
            Ok(()) => Step::Done,
            Err(err) => Step::Invalid(err),
        }
    }

    /// Bytes indexed so far.
    pub fn position(&self) -> usize {
        self.pos
    }
}

/// What the grammar allows next, outside a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    /// A value: at the start, after `:` and after `,` in an array.
    Value,
    /// A value or `]`: just after `[`.
    ValueOrClose,
    /// A member name or `}`: just after `{`.
    KeyOrClose,
    /// A member name: after `,` in an object.
    Key,
    Colon,
    /// `,` or the container's closing bracket, after a value inside one.
    CommaOrClose,
    /// Only whitespace: the top-level value is complete.
    End,
}

/// The token being read when a chunk ends in the middle of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    None,
    Str {
        key: bool,
        escape: Escape,
    },
    Num(Num),
    /// `word` with `matched` bytes read.
    Literal {
        word: &'static [u8],
        matched: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Escape {
    None,
    /// Just after `\`.
    Backslash,
    /// Inside `\uXXXX`, with this many hex digits left.
    Hex(u8),
}

/// Number grammar (RFC 8259): `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Num {
    Minus,
    Zero,
    Int,
    Dot,
    Frac,
    Exp,
    ExpSign,
    ExpDigits,
}

impl Num {
    fn next(self, b: u8) -> Option<Num> {
        use Num::*;
        match (self, b) {
            (Minus, b'0') => Some(Zero),
            (Minus, b'1'..=b'9') => Some(Int),
            (Int, b'0'..=b'9') => Some(Int),
            (Zero | Int, b'.') => Some(Dot),
            (Dot | Frac, b'0'..=b'9') => Some(Frac),
            (Zero | Int | Frac, b'e' | b'E') => Some(Exp),
            (Exp, b'+' | b'-') => Some(ExpSign),
            (Exp | ExpSign | ExpDigits, b'0'..=b'9') => Some(ExpDigits),
            _ => None,
        }
    }

    fn can_end(self) -> bool {
        matches!(self, Num::Zero | Num::Int | Num::Frac | Num::ExpDigits)
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// A streaming JSON validator that records where the pretty-printed lines
/// start. Feed it the body in order, in chunks of any size, then call
/// [`finish`](Self::finish). Any chunking gives the same lines.
#[derive(Clone, Debug)]
pub struct JsonIndexer {
    /// Absolute offset of the next byte.
    pos: u64,
    expect: Expect,
    token: Token,
    /// Open containers, innermost last: `true` for an object.
    stack: Vec<bool>,
    /// The next token starts a new line (set after `{`, `[` and `,`, and at
    /// the start).
    line_break: bool,
}

impl Default for JsonIndexer {
    fn default() -> Self {
        JsonIndexer::new()
    }
}

impl JsonIndexer {
    pub fn new() -> Self {
        JsonIndexer {
            pos: 0,
            expect: Expect::Value,
            token: Token::None,
            stack: Vec::new(),
            line_break: true,
        }
    }

    /// Reads the next bytes of the body, appending the lines that start in
    /// them to `out`. After an error the indexer must not be fed again.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<Line>) -> Result<(), InvalidJson> {
        for &b in chunk {
            self.byte(b, out)?;
            self.pos += 1;
        }
        Ok(())
    }

    /// Ends the body: the JSON must be complete.
    pub fn finish(&mut self) -> Result<(), InvalidJson> {
        if let Token::Num(num) = self.token {
            if !num.can_end() {
                return Err(self.error());
            }
            self.token = Token::None;
            self.after_value();
        }
        if self.token == Token::None && self.expect == Expect::End {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn error(&self) -> InvalidJson {
        InvalidJson { offset: self.pos }
    }

    fn after_value(&mut self) {
        self.expect = if self.stack.is_empty() {
            Expect::End
        } else {
            Expect::CommaOrClose
        };
    }

    /// A token starts at the current byte: it opens a line after a break.
    fn token_start(&mut self, out: &mut Vec<Line>) -> Result<(), InvalidJson> {
        if self.line_break {
            self.line_break = false;
            self.push_line(self.stack.len(), out)?;
        }
        Ok(())
    }

    fn push_line(&self, depth: usize, out: &mut Vec<Line>) -> Result<(), InvalidJson> {
        // Offsets are u32: a body past 4 GiB is not indexed as JSON.
        let offset = u32::try_from(self.pos).map_err(|_| self.error())?;
        out.push(Line {
            offset,
            depth: depth as u32,
        });
        Ok(())
    }

    fn expect_value(&self) -> Result<(), InvalidJson> {
        match self.expect {
            Expect::Value | Expect::ValueOrClose => Ok(()),
            _ => Err(self.error()),
        }
    }

    fn byte(&mut self, b: u8, out: &mut Vec<Line>) -> Result<(), InvalidJson> {
        match self.token {
            Token::None => {}
            Token::Str { key, escape } => {
                let escape = match (escape, b) {
                    (Escape::None, b'"') => {
                        self.token = Token::None;
                        if key {
                            self.expect = Expect::Colon;
                        } else {
                            self.after_value();
                        }
                        return Ok(());
                    }
                    (Escape::None, b'\\') => Escape::Backslash,
                    (_, 0x00..=0x1f) => return Err(self.error()),
                    (Escape::None, _) => Escape::None,
                    (Escape::Backslash, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                        Escape::None
                    }
                    (Escape::Backslash, b'u') => Escape::Hex(4),
                    (Escape::Backslash, _) => return Err(self.error()),
                    (Escape::Hex(left), _) if b.is_ascii_hexdigit() => {
                        if left == 1 {
                            Escape::None
                        } else {
                            Escape::Hex(left - 1)
                        }
                    }
                    (Escape::Hex(_), _) => return Err(self.error()),
                };
                self.token = Token::Str { key, escape };
                return Ok(());
            }
            Token::Num(num) => {
                if let Some(next) = num.next(b) {
                    self.token = Token::Num(next);
                    return Ok(());
                }
                if !num.can_end() {
                    return Err(self.error());
                }
                // The number ended; this byte is read as structure below.
                self.token = Token::None;
                self.after_value();
            }
            Token::Literal { word, matched } => {
                if word[usize::from(matched)] != b {
                    return Err(self.error());
                }
                let matched = matched + 1;
                if usize::from(matched) == word.len() {
                    self.token = Token::None;
                    self.after_value();
                } else {
                    self.token = Token::Literal { word, matched };
                }
                return Ok(());
            }
        }

        if is_ws(b) {
            return Ok(());
        }
        match b {
            b'{' | b'[' => {
                self.expect_value()?;
                self.token_start(out)?;
                let object = b == b'{';
                self.stack.push(object);
                self.expect = if object {
                    Expect::KeyOrClose
                } else {
                    Expect::ValueOrClose
                };
                self.line_break = true;
            }
            b'}' | b']' => {
                let object = b == b'}';
                let empty = match (self.expect, object) {
                    (Expect::KeyOrClose, true) | (Expect::ValueOrClose, false) => true,
                    (Expect::CommaOrClose, _) => false,
                    _ => return Err(self.error()),
                };
                if self.stack.pop() != Some(object) {
                    return Err(self.error());
                }
                self.line_break = false;
                if !empty {
                    // The closing bracket of a non-empty container goes on
                    // its own line, at the container's depth.
                    self.push_line(self.stack.len(), out)?;
                }
                self.after_value();
            }
            b',' => {
                if self.expect != Expect::CommaOrClose {
                    return Err(self.error());
                }
                self.expect = if self.stack.last() == Some(&true) {
                    Expect::Key
                } else {
                    Expect::Value
                };
                self.line_break = true;
            }
            b':' => {
                if self.expect != Expect::Colon {
                    return Err(self.error());
                }
                self.expect = Expect::Value;
            }
            b'"' => {
                let key = match self.expect {
                    Expect::Key | Expect::KeyOrClose => true,
                    Expect::Value | Expect::ValueOrClose => false,
                    _ => return Err(self.error()),
                };
                self.token_start(out)?;
                self.token = Token::Str {
                    key,
                    escape: Escape::None,
                };
            }
            b'-' | b'0'..=b'9' => {
                self.expect_value()?;
                self.token_start(out)?;
                self.token = Token::Num(match b {
                    b'-' => Num::Minus,
                    b'0' => Num::Zero,
                    _ => Num::Int,
                });
            }
            b't' | b'f' | b'n' => {
                self.expect_value()?;
                self.token_start(out)?;
                let word: &'static [u8] = match b {
                    b't' => b"true",
                    b'f' => b"false",
                    _ => b"null",
                };
                self.token = Token::Literal { word, matched: 1 };
            }
            _ => return Err(self.error()),
        }
        Ok(())
    }
}

/// Builds a rendered line, stopping once `max` bytes are reached.
struct LineWriter {
    out: Vec<u8>,
    spans: Vec<(Range<usize>, TokenKind)>,
    max: usize,
}

impl LineWriter {
    fn full(&self) -> bool {
        self.out.len() >= self.max
    }

    fn token(&mut self, bytes: &[u8], kind: TokenKind) {
        let start = self.out.len();
        self.out.extend_from_slice(bytes);
        self.spans.push((start..self.out.len(), kind));
    }

    /// Cuts to `max` at a character boundary and decodes. Spans survive only
    /// if the line is valid UTF-8.
    fn finish(mut self) -> RenderedLine {
        let mut truncated = false;
        match String::from_utf8(self.out) {
            Ok(mut text) => {
                if text.len() > self.max {
                    let mut cut = self.max;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.truncate(cut);
                    truncated = true;
                    self.spans.retain_mut(|(range, _)| {
                        range.end = range.end.min(cut);
                        range.start < range.end
                    });
                }
                RenderedLine {
                    text,
                    spans: self.spans,
                    truncated,
                }
            }
            Err(err) => {
                let mut bytes = err.into_bytes();
                if bytes.len() > self.max {
                    bytes.truncate(self.max);
                    truncated = true;
                }
                RenderedLine {
                    text: String::from_utf8_lossy(&bytes).into_owned(),
                    spans: Vec::new(),
                    truncated,
                }
            }
        }
    }
}

/// Renders the bytes of one pretty line: indent, then its tokens with the
/// body's whitespace dropped and a space after `:`.
fn render_pretty(src: &[u8], depth: u32, max: usize) -> RenderedLine {
    let indent = (depth as usize).saturating_mul(INDENT).min(max);
    let mut w = LineWriter {
        out: Vec::with_capacity((indent + src.len()).min(max + 4)),
        spans: Vec::new(),
        max,
    };
    w.out.resize(indent, b' ');
    let mut i = 0;
    while i < src.len() && !w.full() {
        let b = src[i];
        match b {
            b'"' => {
                let start = i;
                i += 1;
                while i < src.len() {
                    match src[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                let end = i.min(src.len());
                let mut next = end;
                while next < src.len() && is_ws(src[next]) {
                    next += 1;
                }
                let kind = if src.get(next) == Some(&b':') {
                    TokenKind::Key
                } else {
                    TokenKind::String
                };
                w.token(&src[start..end], kind);
                continue;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < src.len()
                    && matches!(src[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    i += 1;
                }
                w.token(&src[start..i], TokenKind::Number);
                continue;
            }
            b't' | b'f' | b'n' => {
                let start = i;
                while i < src.len() && src[i].is_ascii_alphabetic() {
                    i += 1;
                }
                w.token(&src[start..i], TokenKind::Literal);
                continue;
            }
            b':' => {
                w.token(b":", TokenKind::Punctuation);
                w.out.push(b' ');
            }
            b'{' | b'}' | b'[' | b']' | b',' => w.token(&[b], TokenKind::Punctuation),
            _ if is_ws(b) => {}
            _ => w.out.push(b),
        }
        i += 1;
    }
    let mut line = w.finish();
    // Stopped at the limit with tokens left: cut as well.
    if src[i.min(src.len())..].iter().any(|&b| !is_ws(b)) {
        line.truncated = true;
    }
    line
}

/// Renders the bytes of one raw line, without its line ending.
fn render_raw(src: &[u8], max: usize) -> RenderedLine {
    let src = src.strip_suffix(b"\n").unwrap_or(src);
    let src = src.strip_suffix(b"\r").unwrap_or(src);
    let take = src.len().min(max.saturating_add(4));
    let w = LineWriter {
        out: src[..take].to_vec(),
        spans: Vec::new(),
        max,
    };
    let mut line = w.finish();
    line.spans.clear();
    line.truncated |= take < src.len();
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: usize = 4096;

    fn text(body: &[u8], index: &LineIndex) -> String {
        (0..index.visible_len())
            .map(|i| index.render(body, i, MAX).text + "\n")
            .collect()
    }

    fn pretty(body: &str) -> String {
        let index = LineIndex::pretty(body.as_bytes()).expect("valid JSON");
        text(body.as_bytes(), &index)
    }

    fn lines_in_chunks(body: &[u8], chunks: &[usize]) -> Result<Vec<Line>, InvalidJson> {
        let mut indexer = JsonIndexer::new();
        let mut out = Vec::new();
        let mut rest = body;
        for &n in chunks {
            let (chunk, tail) = rest.split_at(n.min(rest.len()));
            indexer.feed(chunk, &mut out)?;
            rest = tail;
        }
        indexer.feed(rest, &mut out)?;
        indexer.finish()?;
        Ok(out)
    }

    /// A document with every kind of token, escapes and nesting.
    const MIXED: &str = r#" {"id": 12, "neg":-0.5e+3, "ok": true, "no" :false, "nil":null,
        "s": "a \"quoted\" {[,:]} \\ \n line \u00e9\u0041", "k\"ey": "v",
        "empty_o": {}, "empty_a": [ ], "list": [1, [2, {"x": [ ]}], "three"],
        "deep": {"a": {"b": {"c": [0]}}}} "#;

    #[test]
    fn pretty_prints_with_two_spaces() {
        assert_eq!(
            pretty(r#"{"a":1,"b":[1,2],"c":{},"d":[],"e":{"f":null}}"#),
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": {},\n  \"d\": [],\n  \
             \"e\": {\n    \"f\": null\n  }\n}\n"
        );
    }

    #[test]
    fn the_body_whitespace_does_not_matter() {
        let compact = r#"{"a":[1,{"b":"x y"}],"c":{}}"#;
        let spread = "\r\n {\t\"a\" :\n [ 1 ,\n { \"b\" : \"x y\" } ] ,\n \"c\" : { \n } }\n\n";
        assert_eq!(pretty(compact), pretty(spread));
    }

    #[test]
    fn top_level_scalars_are_one_line() {
        assert_eq!(pretty("  42 "), "42\n");
        assert_eq!(pretty("\"hi\""), "\"hi\"\n");
        assert_eq!(pretty("null"), "null\n");
        assert_eq!(pretty("[]"), "[]\n");
        assert_eq!(pretty("-0.5E-7"), "-0.5E-7\n");
    }

    #[test]
    fn strings_keep_escaped_quotes_newlines_and_brackets() {
        let body = r#"{"s":"a \"b\" {[,:]} \\","k\"ey":"line\nnext"}"#;
        assert_eq!(
            pretty(body),
            "{\n  \"s\": \"a \\\"b\\\" {[,:]} \\\\\",\n  \"k\\\"ey\": \"line\\nnext\"\n}\n"
        );
    }

    #[test]
    fn every_chunking_gives_the_same_lines() {
        let body = MIXED.as_bytes();
        let whole = lines_in_chunks(body, &[]).expect("valid JSON");
        assert!(whole.len() > 20);
        for split in 0..=body.len() {
            assert_eq!(
                lines_in_chunks(body, &[split]).unwrap(),
                whole,
                "split at {split}"
            );
        }
        let ones = vec![1; body.len()];
        assert_eq!(lines_in_chunks(body, &ones).unwrap(), whole);
        for size in [2, 3, 7, 64] {
            let chunks = vec![size; body.len() / size + 1];
            assert_eq!(
                lines_in_chunks(body, &chunks).unwrap(),
                whole,
                "size {size}"
            );
        }
    }

    #[test]
    fn the_formatter_steps_through_chunks() {
        // Larger than the first chunk and one more, so it takes three steps.
        let mut body = b"[".to_vec();
        let mut i = 0;
        while body.len() < FIRST_CHUNK_BYTES + CHUNK_BYTES + 10 {
            if i > 0 {
                body.push(b',');
            }
            body.extend_from_slice(format!(r#"{{"i":{i},"s":"x\"y"}}"#).as_bytes());
            i += 1;
        }
        body.push(b']');

        let mut formatter = Formatter::new();
        let mut index = LineIndex::pretty_in_progress();
        let mut steps = 0;
        loop {
            let mut out = Vec::new();
            let step = formatter.step(&body, &mut out);
            index.extend(&out);
            steps += 1;
            match step {
                Step::More => assert!(!index.is_complete()),
                Step::Done => break,
                Step::Invalid(err) => panic!("{err}"),
            }
        }
        index.complete();
        assert_eq!(steps, 3);
        assert_eq!(formatter.position(), body.len());
        assert_eq!(index, LineIndex::pretty(&body).unwrap());
    }

    #[test]
    fn an_index_in_progress_hides_its_last_line() {
        let body = br#"[1,2,3]"#;
        let mut indexer = JsonIndexer::new();
        let mut out = Vec::new();
        indexer.feed(&body[..4], &mut out).unwrap();
        let mut index = LineIndex::pretty_in_progress();
        index.extend(&out);
        // Lines `[`, `1,` and `2` have started; `2` may still grow.
        assert_eq!(index.lines().len(), 3);
        assert_eq!(index.visible_len(), 2);
        assert_eq!(index.render(body, 1, MAX).text, "  1,");
    }

    #[test]
    fn deep_nesting_needs_no_recursion() {
        const DEPTH: usize = 100_000;
        let mut body = vec![b'['; DEPTH];
        body.extend(std::iter::repeat_n(b']', DEPTH));
        let index = LineIndex::pretty(&body).expect("valid JSON");
        // Every `[` but the innermost on its own line, `[]`, every `]`.
        assert_eq!(index.lines().len(), 2 * DEPTH - 1);
        assert_eq!(index.lines()[DEPTH - 1].depth, (DEPTH - 1) as u32);
        assert_eq!(index.lines().last().unwrap().depth, 0);
        // The indent is capped by the render limit, not laid out whole.
        let deepest = index.render(&body, DEPTH - 1, 80);
        assert_eq!(deepest.text, " ".repeat(80));
        assert!(deepest.truncated);
        // Unbalanced deep input is an error, not a crash.
        assert!(LineIndex::pretty(&body[..2 * DEPTH - 1]).is_err());
    }

    #[test]
    fn invalid_json_is_rejected_where_it_breaks() {
        let cases: &[(&str, u64)] = &[
            (r#"{"a":1,}"#, 7),
            ("[1 2]", 3),
            ("tru", 3),
            ("trUe", 2),
            (r#"{"a"}"#, 4),
            ("{} x", 3),
            (r#"{"a":"open"#, 10),
            ("\"tab\there\"", 4),
            ("01", 1),
            ("1.", 2),
            ("-", 1),
            (r#""\x""#, 2),
            (r#""\u12g4""#, 5),
            ("[}", 1),
            ("{]", 1),
            (":", 0),
            ("", 0),
            ("   ", 3),
            ("\u{feff}{}", 0),
        ];
        for &(body, offset) in cases {
            let err = LineIndex::pretty(body.as_bytes()).expect_err(body);
            assert_eq!(err, InvalidJson { offset }, "{body:?}");
        }
    }

    #[test]
    fn invalid_json_falls_back_to_raw_lines() {
        let body = b"not json\r\nsecond\n\nfourth\n";
        let index = LineIndex::build(body);
        assert_eq!(index.layout(), Layout::Raw);
        assert_eq!(text(body, &index), "not json\nsecond\n\nfourth\n");
        assert_eq!(LineIndex::build(b"").lines().len(), 0);
        assert_eq!(LineIndex::build(b"\n").lines().len(), 1);
    }

    #[test]
    fn long_lines_are_cut_at_a_character_boundary() {
        let body = format!("[\"{}\"]", "é".repeat(100));
        let index = LineIndex::pretty(body.as_bytes()).unwrap();
        // Indent (2) + quote (1) + `é` (2) is 5 bytes; 6 would split the next `é`.
        let line = index.render(body.as_bytes(), 1, 6);
        assert_eq!(line.text, "  \"é");
        assert!(line.truncated);
        assert_eq!(line.spans, [(2..5, TokenKind::String)]);
        assert!(!index.render(body.as_bytes(), 0, 6).truncated);

        let raw = LineIndex::raw(b"abcdef\nxy");
        let line = raw.render(b"abcdef\nxy", 0, 4);
        assert_eq!((line.text.as_str(), line.truncated), ("abcd", true));
        let line = raw.render(b"abcdef\nxy", 1, 4);
        assert_eq!((line.text.as_str(), line.truncated), ("xy", false));
    }

    #[test]
    fn rendered_lines_carry_token_kinds() {
        let body = br#"{"k" : "v", "n": -1.5e3, "t": [true, null, {}]}"#;
        let index = LineIndex::pretty(body).unwrap();
        let line = index.render(body, 1, MAX);
        assert_eq!(line.text, r#"  "k": "v","#);
        let kinds: Vec<_> = line
            .spans
            .iter()
            .map(|(r, k)| (&line.text[r.clone()], *k))
            .collect();
        assert_eq!(
            kinds,
            [
                ("\"k\"", TokenKind::Key),
                (":", TokenKind::Punctuation),
                ("\"v\"", TokenKind::String),
                (",", TokenKind::Punctuation),
            ]
        );
        let line = index.render(body, 2, MAX);
        assert_eq!(line.spans[2], (7..13, TokenKind::Number));
        let line = index.render(body, 5, MAX);
        assert_eq!(line.text, "    null,");
        assert_eq!(line.spans[0], (4..8, TokenKind::Literal));
    }

    #[test]
    fn non_utf8_strings_render_lossily_without_spans() {
        let body = b"[\"a\xffb\"]";
        let index = LineIndex::pretty(body).unwrap();
        let line = index.render(body, 1, MAX);
        assert_eq!(line.text, "  \"a\u{fffd}b\"");
        assert!(line.spans.is_empty());
    }
}
