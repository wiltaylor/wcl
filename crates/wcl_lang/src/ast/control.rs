//! The block form of a `for` loop and an `if`.
//!
//! `for x in list { … }` and `if test { … } else { … }` are items of a
//! block body. The language gives them a syntax and no meaning of their
//! own: each parses to an ordinary [`Block`](super::Block) of the kind
//! named here, so a host that wants them declares the kinds as
//! `@contextual` and expands them, as it does any other generator. In a
//! document whose host does not, the kind is unregistered and the schema
//! check says so.
//!
//! The names of the head's fields start with `$`, which no written name
//! can, so they never shadow a name the body uses.

/// Kind of the block a `for` parses to.
pub const FOR_KIND: &str = "for";
/// Kind of the block an `if` parses to.
pub const IF_KIND: &str = "if";
/// Kind of the block an `else` parses to: the last item of its `if`. An
/// `else if` is an `else` that holds only an `if`.
pub const ELSE_KIND: &str = "else";
/// Field of a `for` block holding the list it walks.
pub const FOR_LIST: &str = "$in";
/// Field of a `for` block holding the loop name, as a symbol.
pub const FOR_NAME: &str = "$name";
/// Field of an `if` block holding its test.
pub const IF_TEST: &str = "$test";
