//! Parsing markup literals: `html { … }`.

use crate::ast::{
    Expr, MarkupBody, MarkupElse, MarkupIf, MarkupItem, MarkupKind, MarkupLit, MarkupName,
    MarkupNode, Span,
};
use crate::diagnostics::ParseError;
use crate::lexer::TokenKind;

use super::{Parser, describe};

impl Parser<'_> {
    /// Whether the next two tokens open a markup literal: a name with a
    /// `{` after it on the same line, where nothing has claimed the `{`
    /// (see `Parser::head_depth`).
    pub(super) fn at_markup(&mut self) -> Result<bool, ParseError> {
        if self
            .head_depth
            .is_some_and(|depth| self.open_delims.len() <= depth)
        {
            return Ok(false);
        }
        if !matches!(self.peek()?.kind, TokenKind::Ident(_)) {
            return Ok(false);
        }
        self.at_same_line_brace2()
    }

    /// Whether the token after next is a `{` on the same line as the next.
    fn at_same_line_brace2(&mut self) -> Result<bool, ParseError> {
        let after = self.peek2()?;
        Ok(matches!(after.kind, TokenKind::LBrace) && !after.preceded_by_newline)
    }

    /// Whether the next token is a `{` on the same line as the last one.
    fn at_same_line_brace(&mut self) -> Result<bool, ParseError> {
        let next = self.peek()?;
        Ok(matches!(next.kind, TokenKind::LBrace) && !next.preceded_by_newline)
    }

    /// Parse an expression that a `{` follows: a condition, a scrutinee,
    /// a list to walk or an element's label. A name before that `{` is a
    /// name and not the start of a markup literal.
    pub(super) fn parse_head_expr(&mut self) -> Result<(Expr, Span), ParseError> {
        let outer = self.head_depth.replace(self.open_delims.len());
        let parsed = self.parse_expr();
        self.head_depth = outer;
        parsed
    }

    /// Parse `vocabulary { … }`.
    pub(super) fn parse_markup(&mut self) -> Result<(Expr, Span), ParseError> {
        let (vocabulary, vocabulary_span) = self.bump_ident("expected a markup vocabulary")?;
        let body = self.parse_markup_body()?;
        let span = Span::new(vocabulary_span.start, body.span.end);
        Ok((
            Expr::Markup(Box::new(MarkupLit {
                vocabulary,
                vocabulary_span,
                body,
                span,
            })),
            span,
        ))
    }

    /// Parse a markup `{ … }`, whose `{` is the next token.
    fn parse_markup_body(&mut self) -> Result<MarkupBody, ParseError> {
        self.enter_recursion()?;
        let open = self.expect(TokenKind::LBrace, "expected '{'")?;
        let mut items: Vec<MarkupItem> = Vec::new();
        let close = loop {
            let next = self.peek()?;
            if matches!(next.kind, TokenKind::RBrace) {
                break self.bump()?;
            }
            if matches!(next.kind, TokenKind::Eof) {
                let span = open.span;
                return Err(self.err("markup is never closed", span, "this '{' has no '}'"));
            }
            let leading_trivia = self.peek_leading_trivia()?;
            let start = self.peek()?.span.start;
            let kind = self.parse_markup_kind()?;
            let mut item = MarkupItem {
                kind,
                span: Span::new(start, self.last_end),
                leading_trivia,
                trailing_comment: None,
            };
            self.end_markup_item()?;
            item.trailing_comment = self.take_same_line_comment()?;
            items.push(item);
        };
        self.leave_recursion();
        let one_line = !self.src[open.span.end..close.span.start].contains('\n');
        Ok(MarkupBody {
            items,
            one_line,
            trailing_trivia: close.leading_trivia,
            span: Span::new(open.span.start, close.span.end),
        })
    }

    /// Require the end of an item: a new line, a `;`, or the `}` that
    /// closes the body. Without it `a "x" href = "/"` would give the
    /// attribute to the element around the `a`.
    fn end_markup_item(&mut self) -> Result<(), ParseError> {
        let next = self.peek()?;
        if next.preceded_by_newline || matches!(next.kind, TokenKind::RBrace | TokenKind::Eof) {
            return Ok(());
        }
        if matches!(next.kind, TokenKind::Semi) {
            self.bump()?;
            return Ok(());
        }
        let span = next.span;
        let found = describe(&next.kind);
        Err(self.err(
            format!("expected a new line or ';' after this markup item, found {found}"),
            span,
            "put attributes in the element's '{ }', and several values in a list '[a, b]'",
        ))
    }

    /// Parse one item of a markup body.
    fn parse_markup_kind(&mut self) -> Result<MarkupKind, ParseError> {
        match &self.peek()?.kind {
            TokenKind::If => {
                self.bump()?;
                Ok(MarkupKind::If(Box::new(self.parse_markup_if()?)))
            }
            TokenKind::DotDot => self.parse_markup_spread(),
            TokenKind::Str(_) => self.parse_markup_string(),
            TokenKind::Ident(word) if word == "let" || word == "for" => {
                let is_let = word == "let";
                // `for = "id"` is an attribute; `for x in …` a loop.
                let next = self.peek2()?;
                if next.preceded_by_newline || !matches!(next.kind, TokenKind::Ident(_)) {
                    return self.parse_markup_named();
                }
                self.bump()?;
                if is_let {
                    self.parse_markup_let()
                } else {
                    self.parse_markup_for()
                }
            }
            TokenKind::Ident(_) => self.parse_markup_named(),
            other => {
                let found = describe(other);
                let span = self.peek()?.span;
                Err(self.err(
                    format!("expected an element, an attribute or text, found {found}"),
                    span,
                    "place a value here with '...value'",
                ))
            }
        }
    }

    /// Parse `name = expr`, the `let` consumed.
    fn parse_markup_let(&mut self) -> Result<MarkupKind, ParseError> {
        let (name, name_span) = self.bump_ident("expected a name after 'let'")?;
        self.expect(TokenKind::Eq, "expected '=' after the name")?;
        let (value, _) = self.parse_expr()?;
        Ok(MarkupKind::Let {
            name,
            name_span,
            value,
        })
    }

    /// Parse `name in list { … }`, the `for` consumed.
    fn parse_markup_for(&mut self) -> Result<MarkupKind, ParseError> {
        let (binder, binder_span) = self.bump_ident("expected a name after 'for'")?;
        let (word, word_span) = self.bump_ident("expected 'in' after the loop name")?;
        if word != "in" {
            return Err(self.err(
                format!("expected 'in' after the loop name, found '{word}'"),
                word_span,
                "write `for item in list { … }`",
            ));
        }
        let (iter, _) = self.parse_head_expr()?;
        let body = self.parse_markup_body()?;
        Ok(MarkupKind::For {
            binder,
            binder_span,
            iter,
            body,
        })
    }

    /// Parse a conditional, the `if` consumed.
    fn parse_markup_if(&mut self) -> Result<MarkupIf, ParseError> {
        let pattern = if matches!(&self.peek()?.kind, TokenKind::Ident(s) if s == "let") {
            self.bump()?;
            let pattern = self.parse_pattern()?;
            self.expect(TokenKind::Eq, "expected '=' after pattern in 'if let'")?;
            Some(pattern)
        } else {
            None
        };
        let (cond, _) = self.parse_head_expr()?;
        let then_body = self.parse_markup_body()?;
        let otherwise = if matches!(self.peek()?.kind, TokenKind::Else) {
            self.bump()?;
            Some(if matches!(self.peek()?.kind, TokenKind::If) {
                // An `else if` chain nests without opening a brace, so
                // each link counts as a level of its own.
                self.enter_recursion()?;
                self.bump()?;
                let branch = self.parse_markup_if()?;
                self.leave_recursion();
                MarkupElse::If(Box::new(branch))
            } else {
                MarkupElse::Body(self.parse_markup_body()?)
            })
        } else {
            None
        };
        Ok(MarkupIf {
            pattern,
            cond,
            then_body,
            otherwise,
        })
    }

    /// Parse `...expr`. The lexer reads the dots as `..` and `.`.
    fn parse_markup_spread(&mut self) -> Result<MarkupKind, ParseError> {
        let dots = self.bump()?;
        let dot = self.bump()?;
        if !matches!(dot.kind, TokenKind::Dot) || dot.span.start != dots.span.end {
            return Err(self.err("expected '...'", dots.span, "write `...value`"));
        }
        Ok(MarkupKind::Spread(self.parse_expr()?.0))
    }

    /// Parse an item that starts with a string: a quoted element, a
    /// quoted attribute, or text.
    fn parse_markup_string(&mut self) -> Result<MarkupKind, ParseError> {
        let (text, span) = self.parse_value_expr()?;
        if self.at_same_line_brace()? {
            return Ok(MarkupKind::Node(Box::new(MarkupNode {
                name: MarkupName::Quoted(text, span),
                label: None,
                body: Some(self.parse_markup_body()?),
            })));
        }
        if matches!(self.peek()?.kind, TokenKind::Eq) {
            self.bump()?;
            let (value, _) = self.parse_expr()?;
            return Ok(MarkupKind::Attr {
                name: MarkupName::Quoted(text, span),
                value,
            });
        }
        Ok(MarkupKind::Text(text))
    }

    /// Parse an item that starts with a bare name: an attribute when `=`
    /// follows, else an element.
    fn parse_markup_named(&mut self) -> Result<MarkupKind, ParseError> {
        // The label parser joins `font-size` into one name.
        let (name, span) = self.parse_label_ident()?;
        let Expr::Identifier(name, _) = name else {
            unreachable!("parse_label_ident returns an identifier");
        };
        if name.contains('/') {
            return Err(self.err(
                format!("'{name}' is not a name"),
                span,
                "a name holds letters, digits, '_' and '-'",
            ));
        }
        let name = MarkupName::Known(name, span);
        if matches!(self.peek()?.kind, TokenKind::Eq) {
            self.bump()?;
            let (value, _) = self.parse_expr()?;
            return Ok(MarkupKind::Attr { name, value });
        }
        let next = self.peek()?;
        let has_label = !next.preceded_by_newline
            && !matches!(
                next.kind,
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Semi | TokenKind::Eof
            );
        let label = if has_label {
            Some(self.parse_head_expr()?.0)
        } else {
            None
        };
        let body = if self.at_same_line_brace()? {
            Some(self.parse_markup_body()?)
        } else {
            None
        };
        Ok(MarkupKind::Node(Box::new(MarkupNode { name, label, body })))
    }
}
