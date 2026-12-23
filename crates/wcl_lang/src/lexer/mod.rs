//! The lexer: source bytes in, [`Token`]s out.
//!
//! Beyond the usual tokenization, it does two things worth knowing. It
//! resolves numeric type suffixes (`8080u32`) into typed [`NumberLit`]s
//! at lex time, so the parser never re-reads a literal's text. And it
//! collects comments and blank lines as [`Trivia`] attached to the token
//! that follows them, which is how `wcl fmt` round-trips a file without
//! losing what the author wrote between items.
//!
//! This file is the dispatch state machine — one byte of lookahead
//! deciding what to scan next — plus the trivia collection that runs
//! between tokens. What it hands off to:
//!
//! - [`token`] — what a token *is*: the kinds, the already-resolved
//!   literal payloads, and the trivia each token carries.
//! - [`numbers`] then [`finalize`] — carving a numeric literal out of
//!   the text, then deciding its type and whether the value fits.
//! - [`strings`] — quoted and heredoc bodies, escapes and `${…}` parts,
//!   plus the prefix that decides which of those apply.

use crate::ast::{Comment, CommentMarker, Span, Trivia};

mod finalize;
mod numbers;
mod strings;
#[cfg(test)]
mod tests;
mod token;

pub use token::{NumberLit, StringEncoding, StringLit, StringPart, Token, TokenKind};

use strings::StringPrefix;

#[derive(Debug, Clone, PartialEq, thiserror::Error, miette::Diagnostic)]
#[error("{message}")]
/// A lexing failure — an unterminated literal, a bad escape, a numeric
/// literal that does not fit its declared type. A
/// [`Diagnostic`](miette::Diagnostic) whose label is [`span`](Self::span);
/// it carries no source text, so attach one to render the snippet.
pub struct LexError {
    /// Human-readable description of the failure.
    pub message: String,
    /// Source span of the offending text.
    #[label]
    pub span: Span,
}

/// Streaming lexer over a source string. Pull tokens with
/// [`Lexer::next_token`] until it yields [`TokenKind::Eof`].
pub struct Lexer<'a> {
    /// The source, as bytes — every token boundary in WCL is ASCII, so
    /// the scanner works bytewise and only decodes UTF-8 inside literals
    /// and identifiers.
    src: &'a [u8],
    /// Byte offset of the next unconsumed byte.
    pos: usize,
    /// Set once the lexer has emitted any non-Eof token. Used by
    /// `collect_trivia` to decide whether a comment can be a *trailing*
    /// (same-line) comment of a previous token, or — at the start of the
    /// file, with no previous token — must stay a leading comment.
    had_prev_token: bool,
    /// True when the previous emitted token was an opening delimiter
    /// (`{` / `[` / `(`). A comment on the same line as an opener (e.g.
    /// `union U {  # note`) belongs to the first member that follows, not
    /// to the opener — so it stays a *leading* comment, not a trailing one.
    prev_open_delim: bool,
    /// Where the previous token ended, when that token ends a value: an
    /// identifier, number, string, `)` or `]`. A `<<` right after one
    /// is a shift, not a heredoc opener — see
    /// [`shift_not_heredoc`](Self::shift_not_heredoc).
    prev_value_end: Option<ValueEnd>,
}

/// The end of a value-shaped token, as recorded in
/// `Lexer::prev_value_end`.
#[derive(Clone, Copy)]
struct ValueEnd {
    /// Byte offset just past the token.
    end: usize,
    /// Whether the token was a closing `)` or `]`, which no heredoc can
    /// follow, as opposed to a name, number or string, which a block
    /// label heredoc can.
    closer: bool,
}

impl<'a> Lexer<'a> {
    /// Start lexing `src` from the beginning, past a UTF-8 byte-order
    /// mark if it opens with one. Spans stay offsets into all of `src`.
    pub fn new(src: &'a str) -> Self {
        Self {
            src: src.as_bytes(),
            pos: if src.starts_with('\u{feff}') {
                '\u{feff}'.len_utf8()
            } else {
                0
            },
            had_prev_token: false,
            prev_open_delim: false,
            prev_value_end: None,
        }
    }

    /// Start lexing `src` at byte offset `pos`, so token spans are
    /// offsets into all of `src`. The parser uses this to lex an
    /// interpolation slot in place, within the outer source.
    pub(crate) fn starting_at(src: &'a str, pos: usize) -> Self {
        Self {
            pos,
            ..Self::new(src)
        }
    }

    /// Consume and return the next token, with any preceding trivia
    /// attached. Yields [`TokenKind::Eof`] at end of input, repeatedly.
    pub fn next_token(&mut self) -> Result<Token, LexError> {
        let (leading_trivia, preceded_by_newline, same_line_comment) = self.collect_trivia();
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Ok(Token {
                kind: TokenKind::Eof,
                span: Span::new(start, start),
                leading_trivia,
                same_line_comment,
                preceded_by_newline,
            });
        };
        let mut tok = self.lex_after_trivia(start, c)?;
        tok.leading_trivia = leading_trivia;
        tok.same_line_comment = same_line_comment;
        tok.preceded_by_newline = preceded_by_newline;
        // A real token has now been produced: any comment that follows
        // it on the same line is a trailing comment of *this* token's
        // node, not a leading comment of the next.
        self.had_prev_token = true;
        self.prev_open_delim = matches!(
            tok.kind,
            TokenKind::LBrace | TokenKind::LBracket | TokenKind::LParen
        );
        self.prev_value_end = match tok.kind {
            TokenKind::Ident(_)
            | TokenKind::Number(_)
            | TokenKind::NumberWithUnit(_)
            | TokenKind::Str(_) => Some(ValueEnd {
                end: tok.span.end,
                closer: false,
            }),
            TokenKind::RParen | TokenKind::RBracket => Some(ValueEnd {
                end: tok.span.end,
                closer: true,
            }),
            _ => None,
        };
        Ok(tok)
    }

    /// Step past the text a failed [`next_token`](Self::next_token) call
    /// rejected, so lexing can carry on after `err`. Skips to the end of
    /// the line the error ends on: the rest of a broken literal would
    /// otherwise lex as a run of bogus tokens. The newline is left in
    /// place (even one the failed token consumed), so the next token
    /// counts as starting a new line. Always moves forward, so a caller
    /// looping on errors terminates.
    pub fn recover(&mut self, err: &LexError) {
        let mut pos = self
            .pos
            .max(err.span.end)
            .max(err.span.start + 1)
            .min(self.src.len());
        if pos > err.span.start + 1 && self.src[pos - 1] == b'\n' {
            pos -= 1;
        }
        while pos < self.src.len() && self.src[pos] != b'\n' {
            pos += 1;
        }
        self.pos = pos;
        self.had_prev_token = true;
        self.prev_open_delim = false;
        self.prev_value_end = None;
    }

    /// Lex one token given the first byte `c`, once trivia has already
    /// been collected. The dispatch table at the heart of the lexer.
    fn lex_after_trivia(&mut self, start: usize, c: u8) -> Result<Token, LexError> {
        match c {
            b'=' => match self.peek_at(1) {
                Some(b'=') => {
                    self.pos += 2;
                    Ok(Token::new(TokenKind::EqEq, Span::new(start, self.pos)))
                }
                Some(b'>') => {
                    self.pos += 2;
                    Ok(Token::new(TokenKind::FatArrow, Span::new(start, self.pos)))
                }
                _ => Ok(self.single(start, TokenKind::Eq)),
            },
            b'!' => Ok(self.two_or_one(start, b'=', TokenKind::BangEq, TokenKind::Bang)),
            b'<' => {
                // A `<<` that continues a value is a shift, which the
                // parser builds from two adjacent `<` tokens.
                if self.peek_at(1) == Some(b'<') && self.shift_not_heredoc(start) {
                    return Ok(self.single(start, TokenKind::Lt));
                }
                // Bare heredoc opener: `<<TAG`. Typed-prefix forms
                // (`ascii<<TAG`, …) route via `lex_ident_or_typed`.
                if self.peek_at(1) == Some(b'<')
                    && matches!(self.peek_at(2), Some(c) if is_ident_start(c))
                {
                    self.pos += 2; // consume `<<`
                    return self.lex_heredoc(start, StringPrefix::plain(StringEncoding::Utf8));
                }
                // Raw heredoc opener: `<<'TAG'` — body taken verbatim.
                if self.peek_at(1) == Some(b'<') && self.peek_at(2) == Some(b'\'') {
                    self.pos += 2; // consume `<<`, leaving the cursor at `'`
                    return self.lex_heredoc(start, StringPrefix::raw_utf8());
                }
                Ok(self.two_or_one(start, b'=', TokenKind::LtEq, TokenKind::Lt))
            }
            b'>' => Ok(self.two_or_one(start, b'=', TokenKind::GtEq, TokenKind::Gt)),
            b'&' => Ok(self.two_or_one(start, b'&', TokenKind::AmpAmp, TokenKind::Amp)),
            b'|' => Ok(self.two_or_one(start, b'|', TokenKind::PipePipe, TokenKind::Pipe)),
            b':' => {
                // `::` for variant paths wins over single `:`.
                if self.peek_at(1) == Some(b':') {
                    self.pos += 2;
                    return Ok(Token::new(
                        TokenKind::ColonColon,
                        Span::new(start, self.pos),
                    ));
                }
                // Tight `:foo` (no whitespace) → Symbol literal.
                if matches!(self.peek_at(1), Some(c) if is_ident_start(c)) {
                    self.pos += 1; // ':'
                    let name_start = self.pos;
                    while matches!(self.peek(), Some(c) if is_ident_cont(c)) {
                        self.pos += 1;
                    }
                    let name = std::str::from_utf8(&self.src[name_start..self.pos])
                        .expect("ident is ASCII")
                        .to_string();
                    Ok(Token::new(
                        TokenKind::Symbol(name),
                        Span::new(start, self.pos),
                    ))
                } else {
                    Ok(self.single(start, TokenKind::Colon))
                }
            }
            b'?' => {
                if self.peek_at(1) == Some(b'?') {
                    self.pos += 2;
                    Ok(Token::new(
                        TokenKind::QuestionQuestion,
                        Span::new(start, self.pos),
                    ))
                } else {
                    Ok(self.single(start, TokenKind::Question))
                }
            }
            b'.' => {
                if self.peek_at(1) == Some(b'.') {
                    self.pos += 2;
                    Ok(Token::new(TokenKind::DotDot, Span::new(start, self.pos)))
                } else {
                    Ok(self.single(start, TokenKind::Dot))
                }
            }
            b',' => Ok(self.single(start, TokenKind::Comma)),
            b';' => Ok(self.single(start, TokenKind::Semi)),
            b'[' => Ok(self.single(start, TokenKind::LBracket)),
            b']' => Ok(self.single(start, TokenKind::RBracket)),
            b'@' => Ok(self.single(start, TokenKind::At)),
            b'(' => Ok(self.single(start, TokenKind::LParen)),
            b')' => Ok(self.single(start, TokenKind::RParen)),
            b'{' => Ok(self.single(start, TokenKind::LBrace)),
            b'}' => Ok(self.single(start, TokenKind::RBrace)),
            b'+' => Ok(self.single(start, TokenKind::Plus)),
            b'*' => Ok(self.single(start, TokenKind::Star)),
            b'/' => Ok(self.single(start, TokenKind::Slash)),
            b'%' => Ok(self.single(start, TokenKind::Percent)),
            b'^' => Ok(self.single(start, TokenKind::Caret)),
            b'~' => Ok(self.single(start, TokenKind::Tilde)),
            b'"' => self.lex_string(start, StringPrefix::plain(StringEncoding::Utf8)),
            b'$' => self.lex_dollar_prefix(start),
            b'-' => {
                // `->` always wins.
                if self.peek_at(1) == Some(b'>') {
                    self.pos += 2;
                    Ok(Token::new(TokenKind::Arrow, Span::new(start, self.pos)))
                } else if matches!(self.peek_at(1), Some(b'0'..=b'9'))
                    && (start == 0 || is_pre_value_separator(self.src[start - 1]))
                {
                    // Tight signed-number form: only when nothing value-shaped
                    // is immediately to the left, so `a - 1` and `a-1` both
                    // parse as subtraction once expressions are evaluated.
                    self.lex_number(start)
                } else {
                    Ok(self.single(start, TokenKind::Dash))
                }
            }
            b'0'..=b'9' => self.lex_number(start),
            c if is_ident_start(c) => self.lex_ident_or_typed(start),
            other => Err(LexError {
                message: format!("unexpected character {:?}", other as char),
                span: Span::new(start, start + 1),
            }),
        }
    }

    /// Whether the `<` at `start` must lex as a plain `<` even though a
    /// heredoc opener (`<<TAG`, `<<'TAG'`) follows: it does when the
    /// previous token ends a value, making the `<<` a shift. A name,
    /// number or string must touch the `<<` (`x<<y`), because a block
    /// label is written `p <<TAG` with a space. A `)` or `]` may be
    /// followed by spaces on the same line, as no heredoc follows one.
    fn shift_not_heredoc(&self, start: usize) -> bool {
        let Some(prev) = self.prev_value_end else {
            return false;
        };
        let gap = &self.src[prev.end..start];
        gap.is_empty() || (prev.closer && gap.iter().all(|&b| b == b' ' || b == b'\t'))
    }

    /// The next byte without consuming it.
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    /// The byte `offset` positions ahead, without consuming anything.
    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    /// Consume and return the next byte.
    fn bump(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    /// Emit a one-byte token, consuming that byte.
    fn single(&mut self, start: usize, kind: TokenKind) -> Token {
        self.pos += 1;
        Token::new(kind, Span::new(start, self.pos))
    }

    /// Emit `two` when the next byte is `follow`, else `one` — the
    /// maximal-munch rule behind pairs like `=` / `==`.
    fn two_or_one(&mut self, start: usize, follow: u8, two: TokenKind, one: TokenKind) -> Token {
        if self.peek_at(1) == Some(follow) {
            self.pos += 2;
            Token::new(two, Span::new(start, self.pos))
        } else {
            self.pos += 1;
            Token::new(one, Span::new(start, self.pos))
        }
    }

    /// Walk through whitespace and comments, capturing each significant
    /// fragment as a [`Trivia`] entry. Returns the accumulated trivia;
    /// `self.pos` is left at the first non-trivia byte. Replaces the
    /// older `skip_trivia` (which silently discarded everything).
    ///
    /// Comment payload is stored without the leading `#` or `//` and
    /// without the trailing newline. Multiple consecutive blank-line
    /// breaks collapse to a single [`Trivia::BlankLine`] — canonical
    /// output emits at most one blank between Items.
    fn collect_trivia(&mut self) -> (Vec<Trivia>, bool, Option<Comment>) {
        let mut out = Vec::new();
        let mut newlines_in_run = 0usize;
        let mut saw_newline = false;
        let mut same_line: Option<Comment> = None;
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r') => {
                    self.pos += 1;
                }
                Some(b'\n') => {
                    self.pos += 1;
                    newlines_in_run += 1;
                    saw_newline = true;
                    // Two consecutive newlines (with only spaces/tabs
                    // between) indicate a blank line. Subsequent
                    // newlines in the same run don't add more breaks
                    // — canonical output is one blank max.
                    if newlines_in_run == 2 {
                        out.push(Trivia::BlankLine);
                    }
                }
                Some(b'#') => {
                    let text = self.consume_line_comment(CommentMarker::Hash);
                    // A comment on the same line as the previous token (no
                    // newline yet in this run, and a previous token exists)
                    // is a trailing comment: divert it instead of pushing
                    // leading trivia. Either way the comment consumed its
                    // line's `\n`, so the run counter advances to 1 — a
                    // genuine blank line *after* the comment still registers.
                    if self.had_prev_token
                        && !self.prev_open_delim
                        && !saw_newline
                        && same_line.is_none()
                    {
                        same_line = Some(text);
                    } else {
                        out.push(Trivia::LineComment(text));
                    }
                    newlines_in_run = 1;
                    saw_newline = true;
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    let text = self.consume_line_comment(CommentMarker::Slashes);
                    if self.had_prev_token
                        && !self.prev_open_delim
                        && !saw_newline
                        && same_line.is_none()
                    {
                        same_line = Some(text);
                    } else {
                        out.push(Trivia::LineComment(text));
                    }
                    newlines_in_run = 1;
                    saw_newline = true;
                }
                _ => break,
            }
        }
        (out, saw_newline, same_line)
    }

    /// Consume a comment opened by `marker`, up to and including the next
    /// `\n` (or EOF), and return it with its text trimmed.
    fn consume_line_comment(&mut self, marker: CommentMarker) -> Comment {
        self.pos += marker.as_str().len();
        let text_start = self.pos;
        while self.peek().is_some_and(|c| c != b'\n') {
            self.pos += 1;
        }
        let body = std::str::from_utf8(&self.src[text_start..self.pos]).unwrap_or("");
        if self.peek().is_some() {
            self.pos += 1;
        }
        Comment::new(marker, body.trim())
    }

    /// Handle the `$`-prefix opener: `$"…"`, `$<<TAG`,
    /// `$ascii"…"`, `$utf16<<TAG`, etc. `self.pos` is on the `$`.
    fn lex_dollar_prefix(&mut self, start: usize) -> Result<Token, LexError> {
        self.pos += 1; // consume `$`
        // Optional encoding name (ascii / utf16 / utf32). Bare $" or
        // $<< default to utf8.
        let encoding_start = self.pos;
        let mut encoding = StringEncoding::Utf8;
        if matches!(self.peek(), Some(c) if is_ident_start(c)) {
            while matches!(self.peek(), Some(c) if is_ident_cont(c)) {
                self.pos += 1;
            }
            let text =
                std::str::from_utf8(&self.src[encoding_start..self.pos]).expect("ident is ASCII");
            match StringPrefix::encoding_from_text(text) {
                Some(enc) => encoding = enc,
                None => {
                    return Err(LexError {
                        message: format!("unknown string encoding '{text}' after '$' prefix"),
                        span: Span::new(encoding_start, self.pos),
                    });
                }
            }
        }
        let prefix = StringPrefix::interp(encoding);
        match self.peek() {
            Some(b'"') => self.lex_string(start, prefix),
            Some(b'<')
                if self.peek_at(1) == Some(b'<')
                    && matches!(self.peek_at(2), Some(c) if is_ident_start(c)) =>
            {
                self.pos += 2; // consume `<<`
                self.lex_heredoc(start, prefix)
            }
            _ => Err(LexError {
                message: "expected '\"' or '<<' after '$' string prefix".into(),
                span: Span::new(start, self.pos),
            }),
        }
    }

    /// Lex an identifier, a keyword, or a typed string literal whose
    /// encoding prefix looks like one (`ascii"…"`).
    fn lex_ident_or_typed(&mut self, start: usize) -> Result<Token, LexError> {
        while matches!(self.peek(), Some(c) if is_ident_cont(c)) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.src[start..self.pos]).expect("ident is ASCII");

        // Check for typed-string prefix: ident immediately followed by `"`.
        if self.peek() == Some(b'"')
            && let Some(encoding) = StringPrefix::encoding_from_text(text)
        {
            return self.lex_string(start, StringPrefix::plain(encoding));
        }

        // Typed heredoc prefix: `ascii<<TAG`, `utf16<<TAG`, etc.
        if self.peek() == Some(b'<')
            && self.peek_at(1) == Some(b'<')
            && matches!(self.peek_at(2), Some(c) if is_ident_start(c))
            && let Some(encoding) = StringPrefix::encoding_from_text(text)
        {
            self.pos += 2; // consume `<<`
            return self.lex_heredoc(start, StringPrefix::plain(encoding));
        }

        let span = Span::new(start, self.pos);
        let kind = keyword(text).unwrap_or_else(|| TokenKind::Ident(text.to_string()));
        Ok(Token::new(kind, span))
    }
}

/// Whether `c` may begin an identifier.
fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

/// Whether `c` may continue an identifier.
fn is_ident_cont(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The token a reserved word lexes as, or `None` when `text` lexes as a
/// plain identifier.
fn keyword(text: &str) -> Option<TokenKind> {
    Some(match text {
        "true" => TokenKind::Bool(true),
        "false" => TokenKind::Bool(false),
        "none" => TokenKind::None,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "match" => TokenKind::Match,
        _ => return None,
    })
}

/// Whether `s` is a reserved word — one the lexer never hands over as an
/// identifier, so it cannot name a field, binding or declaration.
///
/// Words the parser only treats specially in some positions (`type`,
/// `fn`, `let`, `try` …) still lex as identifiers and are not reserved.
pub fn is_keyword(s: &str) -> bool {
    keyword(s).is_some()
}

/// Whether `s` can be written as a bare WCL identifier.
///
/// Every writer that builds source needs this — the formatter deciding
/// whether a key needs quoting, an editing UI validating a new block id.
/// It lives here, on the lexer's own `is_ident_start` / `is_ident_cont`,
/// so a caller's idea of an identifier cannot drift from what the lexer
/// will actually accept back.
pub fn is_identifier(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(c) if is_ident_start(c)) && bytes.all(is_ident_cont)
}

/// Returns true if `b` is the kind of byte that *cannot* end a value
/// expression — whitespace or a punctuation token that opens a fresh
/// value context. Used to decide whether a `-` immediately followed by
/// digits should be folded into a signed numeric literal or emitted as
/// a standalone `Dash` (binary subtraction / unary negation handled by
/// the parser).
fn is_pre_value_separator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\n'
            | b'\r'
            | b'='
            | b'('
            | b'['
            | b'{'
            | b':'
            | b','
            | b';'
            | b'<'
            | b'>'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'&'
            | b'|'
            | b'!'
            | b'?'
            | b'@'
            | b'^'
            | b'~'
    )
}
