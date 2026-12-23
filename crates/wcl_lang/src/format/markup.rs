//! Printing markup literals.

use crate::ast::{MarkupBody, MarkupElse, MarkupIf, MarkupItem, MarkupKind, MarkupLit, MarkupName};

use super::{Printer, trivia_has_comment};

impl Printer {
    /// Print `vocabulary { … }`.
    pub(super) fn print_markup(&mut self, markup: &MarkupLit) {
        self.push(&markup.vocabulary);
        self.push_ch(' ');
        self.print_markup_body(&markup.body);
    }

    /// Print a markup `{ … }`: on one line where the author wrote it on
    /// one and nothing in it needs more, else one item to a line.
    fn print_markup_body(&mut self, body: &MarkupBody) {
        if body.items.is_empty() && !trivia_has_comment(&body.trailing_trivia) {
            self.push("{}");
            return;
        }
        if self.in_slot() || body.one_line {
            let mark = self.buf.len();
            self.push("{ ");
            for (i, item) in body.items.iter().enumerate() {
                if i > 0 {
                    self.push("; ");
                }
                self.print_markup_item(item);
            }
            self.push(" }");
            // A value with only a multi-line form breaks the line; the
            // next pass would then read the body as multi-line.
            if self.in_slot() || !self.buf[mark..].contains('\n') {
                return;
            }
            self.buf.truncate(mark);
        }
        self.push("{");
        self.newline();
        self.depth += 1;
        for item in &body.items {
            self.print_leading_trivia(&item.leading_trivia);
            self.write_indent();
            self.allow_heredoc = item.trailing_comment.is_none();
            self.print_markup_item(item);
            self.allow_heredoc = false;
            self.print_trailing_comment(&item.trailing_comment);
            self.newline();
        }
        self.print_leading_trivia(&body.trailing_trivia);
        self.depth -= 1;
        self.write_indent();
        self.push("}");
    }

    /// Print one item, without its trivia. A heredoc is only printed for
    /// a value that ends the item's line.
    fn print_markup_item(&mut self, item: &MarkupItem) {
        let allow_heredoc = std::mem::take(&mut self.allow_heredoc);
        match &item.kind {
            MarkupKind::Node(node) => {
                self.print_markup_name(&node.name);
                if let Some(label) = &node.label {
                    self.push_ch(' ');
                    self.allow_heredoc = allow_heredoc && node.body.is_none();
                    self.print_expr(label, 0);
                }
                // A quoted name with no `{` would read back as text.
                match &node.body {
                    Some(body)
                        if !body.items.is_empty() || trivia_has_comment(&body.trailing_trivia) =>
                    {
                        self.push_ch(' ');
                        self.print_markup_body(body);
                    }
                    _ if matches!(node.name, MarkupName::Quoted(..)) => self.push(" {}"),
                    _ => {}
                }
            }
            MarkupKind::Attr { name, value } => {
                self.print_markup_name(name);
                self.push(" = ");
                self.allow_heredoc = allow_heredoc;
                self.print_expr(value, 0);
            }
            MarkupKind::Let { name, value, .. } => {
                self.push("let ");
                self.push(name);
                self.push(" = ");
                self.allow_heredoc = allow_heredoc;
                self.print_expr(value, 0);
            }
            MarkupKind::For {
                binder, iter, body, ..
            } => {
                self.push("for ");
                self.push(binder);
                self.push(" in ");
                self.print_expr(iter, 0);
                self.push_ch(' ');
                self.print_markup_body(body);
            }
            MarkupKind::If(branch) => self.print_markup_if(branch),
            MarkupKind::Spread(value) => {
                self.push("...");
                self.print_expr(value, 0);
            }
            MarkupKind::Text(text) => {
                self.allow_heredoc = allow_heredoc;
                self.print_expr(text, 0);
            }
        }
    }

    /// Print a conditional and its `else` chain.
    fn print_markup_if(&mut self, branch: &MarkupIf) {
        self.push("if ");
        if let Some(pattern) = &branch.pattern {
            self.push("let ");
            self.print_pattern(pattern);
            self.push(" = ");
        }
        self.print_expr(&branch.cond, 0);
        self.push_ch(' ');
        self.print_markup_body(&branch.then_body);
        match &branch.otherwise {
            Some(MarkupElse::Body(body)) => {
                self.push(" else ");
                self.print_markup_body(body);
            }
            Some(MarkupElse::If(branch)) => {
                self.push(" else ");
                self.print_markup_if(branch);
            }
            None => {}
        }
    }

    /// Print an element's or attribute's name.
    fn print_markup_name(&mut self, name: &MarkupName) {
        match name {
            MarkupName::Known(name, _) => self.push(name),
            MarkupName::Quoted(name, _) => self.print_expr(name, 0),
        }
    }
}
