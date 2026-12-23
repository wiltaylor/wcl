//! Comments and blank lines: the formatting the tree preserves.
//!
//! The lexer collects these from the source between tokens and the
//! parser hands them to the node it is building; [`crate::format`]
//! re-emits them. Everything else about layout — indentation, brace
//! style, number radix, string-delimiter choice — is reformatted
//! canonically, so what these types carry is exactly what survives a
//! `parse → print` round trip.

/// Side-band formatting hints attached to each top-level [`Item`](super::Item) in
/// `leading_trivia`. The lexer collects these from the source between
/// tokens; the parser hands them to the next Item it builds. The
/// source printer re-emits them so comments and blank-line groupings
/// survive a round-trip. Other formatting (indentation, brace style,
/// number radix, string-delimiter choice) is reformatted canonically
/// — only what's in this enum is preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Trivia {
    /// A line comment on a line of its own.
    LineComment(Comment),
    /// One blank line break between items. Multiple consecutive blank
    /// lines collapse to a single marker — canonical output emits at
    /// most one blank line between any two items.
    BlankLine,
}

/// Which marker a line comment is written with. Both read the same; the
/// printer keeps the author's choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommentMarker {
    /// `# text`
    #[default]
    Hash,
    /// `// text`
    Slashes,
}

impl CommentMarker {
    /// The marker as source text: `#` or `//`.
    pub fn as_str(self) -> &'static str {
        match self {
            CommentMarker::Hash => "#",
            CommentMarker::Slashes => "//",
        }
    }
}

/// One line comment: its marker and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// The marker the author wrote.
    pub marker: CommentMarker,
    /// The text after the marker, trimmed. Holds no newline.
    pub text: String,
}

impl Comment {
    /// A comment holding `text`, written with `marker`.
    pub fn new(marker: CommentMarker, text: impl Into<String>) -> Self {
        Self {
            marker,
            text: text.into(),
        }
    }
}

/// Displays as source text, `// text`. An empty comment is the marker
/// alone, with no trailing space.
impl std::fmt::Display for Comment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.marker.as_str())?;
        if !self.text.is_empty() {
            write!(f, " {}", self.text)?;
        }
        Ok(())
    }
}

/// Comment trivia for one element of a comma-separated expression
/// collection whose elements are bare [`Expr`](super::Expr)s (list literals, call
/// arguments) and so have no struct of their own to hang trivia on. The
/// parser builds one entry per element, index-aligned with the element
/// vec; the evaluator ignores these entirely. `leading` holds comments
/// (and blank lines) printed above the element; `trailing` is a same-line
/// comment printed after it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElemTrivia {
    /// Comments and blank lines printed above the element.
    pub leading: Vec<Trivia>,
    /// A same-line comment printed after the element.
    pub trailing: Option<Comment>,
}

impl ElemTrivia {
    /// True when this element carries a line comment in either position
    /// (blank lines alone don't count — they don't force a multi-line
    /// layout).
    pub fn has_comment(&self) -> bool {
        self.trailing.is_some()
            || self
                .leading
                .iter()
                .any(|t| matches!(t, Trivia::LineComment(_)))
    }
}
