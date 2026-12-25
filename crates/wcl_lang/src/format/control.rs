//! Printing the block form of `for` and `if`.

use crate::ast::control::{ELSE_KIND, FOR_KIND, FOR_LIST, FOR_NAME, IF_KIND, IF_TEST};
use crate::ast::{Block, Expr, Item, Trivia};

use super::{Printer, trivia_has_comment};

impl Printer {
    /// Print `b` when it is a control block, without its trailing
    /// comment. `false`, with nothing printed, for any other block.
    pub(super) fn print_control(&mut self, b: &Block) -> bool {
        match b.kind.as_str() {
            FOR_KIND => {
                let (Some(list), Some(Expr::Symbol(name, _))) =
                    (head(b, FOR_LIST), head(b, FOR_NAME))
                else {
                    return false;
                };
                self.push("for ");
                self.push(name);
                self.push(" in ");
                self.print_expr(list, 0);
                self.push_ch(' ');
                self.print_control_body(&b.items, &b.trailing_trivia);
                true
            }
            IF_KIND => {
                let Some(test) = head(b, IF_TEST) else {
                    return false;
                };
                self.push("if ");
                self.print_expr(test, 0);
                self.push_ch(' ');
                self.print_control_body(&b.items, &b.trailing_trivia);
                if let Some(otherwise) = else_of(b) {
                    self.push(" else ");
                    match sole_if(otherwise) {
                        Some(nested) => {
                            self.print_control(nested);
                        }
                        None => {
                            self.print_control_body(&otherwise.items, &otherwise.trailing_trivia)
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Print `{ … }` around the written items of a control block.
    fn print_control_body(&mut self, items: &[Item], trailing: &[Trivia]) {
        self.push("{");
        let mut written = items.iter().filter(|item| !is_head(item)).peekable();
        if written.peek().is_none() && !trivia_has_comment(trailing) {
            self.push("}");
            return;
        }
        self.newline();
        self.depth += 1;
        for item in written {
            self.print_item(item);
        }
        self.print_leading_trivia(trailing);
        self.depth -= 1;
        self.write_indent();
        self.push("}");
    }
}

/// The expression of the head field `name`.
fn head<'a>(b: &'a Block, name: &str) -> Option<&'a Expr> {
    b.items.iter().find_map(|item| match item {
        Item::Field(f) if f.name == name => Some(&f.expr),
        _ => None,
    })
}

/// The `else` of an `if`.
fn else_of(b: &Block) -> Option<&Block> {
    match b.items.last() {
        Some(Item::Block(last)) if last.kind == ELSE_KIND => Some(last),
        _ => None,
    }
}

/// The `if` that is all an `else` holds, so the pair prints as `else if`.
/// A comment would have no place in that form.
fn sole_if(otherwise: &Block) -> Option<&Block> {
    match otherwise.items.as_slice() {
        [Item::Block(only)]
            if only.kind == IF_KIND
                && only.trailing_comment.is_none()
                && !trivia_has_comment(&only.leading_trivia)
                && !trivia_has_comment(&otherwise.trailing_trivia) =>
        {
            Some(only)
        }
        _ => None,
    }
}

/// Whether `item` is part of a control block's head or its `else`,
/// neither of which the body prints.
fn is_head(item: &Item) -> bool {
    match item {
        Item::Field(f) => f.name.starts_with('$'),
        Item::Block(b) => b.kind == ELSE_KIND,
        _ => false,
    }
}
