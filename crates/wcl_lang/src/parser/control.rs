//! `for` and `if` as items of a block body. See [`crate::ast::control`]
//! for the blocks they parse to.

use crate::ast::control::{ELSE_KIND, FOR_KIND, FOR_LIST, FOR_NAME, IF_KIND, IF_TEST};
use crate::ast::{Block, Decorator, Expr, Field, Item, Span, Trivia};
use crate::diagnostics::ParseError;
use crate::lexer::TokenKind;

use super::Parser;

impl<'a> Parser<'a> {
    /// Parse the item when it is a `for` loop or an `if`; `None` when it
    /// is anything else, with nothing consumed.
    pub(super) fn parse_control_item(
        &mut self,
        decorators: &[Decorator],
    ) -> Result<Option<Item>, ParseError> {
        let head = self.peek()?;
        let head_span = head.span;
        let is_if = matches!(head.kind, TokenKind::If);
        // `for = x` is a field called `for`, and `for "x" { … }` a block.
        let is_for = matches!(&head.kind, TokenKind::Ident(s) if s == FOR_KIND)
            && matches!(self.peek2()?.kind, TokenKind::Ident(_));
        if !is_if && !is_for {
            return Ok(None);
        }
        if let Some(first) = decorators.first() {
            return Err(self.err(
                format!(
                    "decorators are not allowed on '{}'",
                    if is_if { IF_KIND } else { FOR_KIND }
                ),
                first.span,
                "put the decorator on a block inside it",
            ));
        }
        let leading_trivia = self.take_item_trivia();
        self.bump()?;
        let mut block = if is_if {
            self.parse_if_block(head_span.start)?
        } else {
            self.parse_for_block(head_span.start)?
        };
        block.leading_trivia = leading_trivia;
        Ok(Some(Item::Block(block)))
    }

    /// Parse `name in list { … }`, the `for` consumed.
    fn parse_for_block(&mut self, start: usize) -> Result<Block, ParseError> {
        let (name, name_span) = self.bump_ident("expected a name after 'for'")?;
        let (word, word_span) = self.bump_ident("expected 'in' after the loop name")?;
        if word != "in" {
            return Err(self.err(
                format!("expected 'in' after the loop name, found '{word}'"),
                word_span,
                "write `for item in list { … }`",
            ));
        }
        let (list, list_span) = self.parse_head_expr()?;
        let head = vec![
            head_field(FOR_LIST, list, list_span),
            head_field(FOR_NAME, Expr::Symbol(name, name_span), name_span),
        ];
        self.parse_control_body(FOR_KIND, start, head)
    }

    /// Parse `test { … }` and the `else` that may follow, the `if`
    /// consumed.
    fn parse_if_block(&mut self, start: usize) -> Result<Block, ParseError> {
        let (test, test_span) = self.parse_head_expr()?;
        let mut block =
            self.parse_control_body(IF_KIND, start, vec![head_field(IF_TEST, test, test_span)])?;
        if !matches!(self.peek()?.kind, TokenKind::Else) {
            return Ok(block);
        }
        // The comments between `}` and `else` have no line of their own
        // in the printed form, so they close the branch above them.
        if let Some(comment) = self.take_same_line_comment()? {
            block.trailing_trivia.push(Trivia::LineComment(comment));
        }
        let else_tok = self.bump()?;
        block.trailing_trivia.extend(
            else_tok
                .leading_trivia
                .into_iter()
                .filter(|t| matches!(t, Trivia::LineComment(_))),
        );
        let otherwise = if matches!(self.peek()?.kind, TokenKind::If) {
            // An `else if` chain nests without opening a brace, so each
            // link counts as a level of its own.
            self.enter_recursion()?;
            let if_start = self.bump()?.span.start;
            let nested = self.parse_if_block(if_start)?;
            self.leave_recursion();
            Block {
                span: Span::new(else_tok.span.start, nested.span.end),
                items: vec![Item::Block(nested)],
                ..control_block(ELSE_KIND)
            }
        } else {
            self.parse_control_body(ELSE_KIND, else_tok.span.start, Vec::new())?
        };
        block.span = Span::new(start, otherwise.span.end);
        block.items.push(Item::Block(otherwise));
        Ok(block)
    }

    /// Parse the `{ … }` of a control block whose head gave `head`.
    ///
    /// Only blocks and `let` have a meaning when they come and go with a
    /// test or repeat with a loop. Anything else is an error here, where
    /// it can say what to write instead.
    fn parse_control_body(
        &mut self,
        kind: &str,
        start: usize,
        head: Vec<Item>,
    ) -> Result<Block, ParseError> {
        let (body, end, trailing_trivia) = self.parse_items_body(&[])?;
        let mut items = head;
        for item in body {
            let (what, help) = match &item {
                Item::Block(_) | Item::Let(_) => {
                    items.push(item);
                    continue;
                }
                Item::Field(_) => ("a field", "write `name = if test { a } else { b }`"),
                Item::Connection(_) => ("a connection", "move the connection out"),
                _ => ("this item", "move it out"),
            };
            let error = self.err(
                format!("{what} is not allowed inside '{kind}': only blocks and `let` are"),
                item.span(),
                help,
            );
            self.record(error);
        }
        Ok(Block {
            span: Span::new(start, end),
            items,
            trailing_trivia,
            ..control_block(kind)
        })
    }
}

/// A field of a control block's head.
fn head_field(name: &str, expr: Expr, span: Span) -> Item {
    Item::Field(Field {
        name: name.to_string(),
        expr,
        decorators: Vec::new(),
        span,
        leading_trivia: Vec::new(),
        trailing_comment: None,
    })
}

/// A block of `kind` with nothing in it.
fn control_block(kind: &str) -> Block {
    Block {
        kind: kind.to_string(),
        kind_ns: Vec::new(),
        conditional: false,
        slot_decl: None,
        labels: Vec::new(),
        items: Vec::new(),
        decorators: Vec::new(),
        span: Span::new(0, 0),
        leading_trivia: Vec::new(),
        trailing_comment: None,
        trailing_trivia: Vec::new(),
    }
}
