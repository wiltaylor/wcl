//! How a frame or a layout widget arranges the widgets inside it.
//!
//! Two passes: sizes are measured bottom-up ([`Body::natural`]), then the
//! width a frame has to offer goes back down ([`Body::stretch`]) to the
//! widgets that asked for it. [`Body::offsets`] is the one answer to where
//! each widget sits, for drawing and for the edges that end at one.

use wcl_lang::{Block, EvalError, Value};

use super::{GAP, ROW_GAP, Widget};
use crate::render::{field_f64, field_symbol, record_lower_error};

/// The direction a [`Body`] places its widgets in.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Flow {
    /// Top to bottom.
    Column,
    /// Left to right.
    Row,
    /// Row by row, in this many columns of one width.
    Grid(usize),
}

/// Where a widget goes in space it does not fill, on one axis.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Align {
    /// Against the left or top edge.
    Start,
    /// In the middle.
    Middle,
    /// Against the right or bottom edge.
    End,
    /// Spread out, the first and the last against the edges.
    Between,
}

impl Align {
    /// The alignment a symbol names, on either axis.
    fn from_symbol(name: &str) -> Option<Self> {
        match name {
            "left" | "top" => Some(Self::Start),
            "center" | "middle" => Some(Self::Middle),
            "right" | "bottom" => Some(Self::End),
            "between" => Some(Self::Between),
            _ => None,
        }
    }

    /// The offset of something `size` long in `space`. Never negative: what
    /// does not fit starts at the edge.
    fn offset(self, space: f64, size: f64) -> f64 {
        let spare = (space - size).max(0.0);
        match self {
            Self::Start | Self::Between => 0.0,
            Self::Middle => spare / 2.0,
            Self::End => spare,
        }
    }
}

/// The width a widget asks for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fill {
    /// Its own.
    Content,
    /// The width of the column it is in, without making that column any
    /// wider: a rule under a heading.
    Column,
    /// All there is.
    Available,
}

/// The `width` a block declares.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Width {
    /// None: the size of the content.
    Content,
    /// At least this many units.
    AtLeast(f64),
    /// `:fill`.
    Fill,
}

impl Width {
    /// Read a `width` value; one that is neither a number nor `:fill` is
    /// the build's error.
    pub(super) fn read(block: &Block<'_>, value: Option<&Value>) -> Self {
        match value {
            None | Some(Value::None) => Self::Content,
            Some(Value::Symbol(s)) if s == "fill" => Self::Fill,
            Some(value) => match crate::render::value_as_f64(value) {
                Some(px) => Self::AtLeast(px),
                None => {
                    record_lower_error(
                        block,
                        EvalError::user_error(
                            format!(
                                "the `width` of `{}` must be a number or `:fill`",
                                block.kind()
                            ),
                            block.span(),
                        ),
                    );
                    Self::Content
                }
            },
        }
    }
}

/// Widgets, and how they are arranged.
pub(super) struct Body<'a> {
    /// The widgets, in source order.
    pub(super) items: Vec<Widget<'a>>,
    /// The direction they go in.
    pub(super) flow: Flow,
    /// The space between two of them.
    pub(super) gap: f64,
    /// Horizontal alignment, when the author set one.
    pub(super) align: Option<Align>,
    /// Vertical alignment.
    pub(super) valign: Align,
    /// The width of a grid's columns, once laid out.
    cell: f64,
}

impl<'a> Body<'a> {
    /// `items` arranged in `flow`, with the flow's own gap and alignment.
    pub(super) fn new(items: Vec<Widget<'a>>, flow: Flow) -> Self {
        let cell = items.iter().map(|c| c.w).fold(0.0, f64::max);
        Self {
            items,
            flow,
            gap: if flow == Flow::Row { ROW_GAP } else { GAP },
            align: None,
            valign: if flow == Flow::Row {
                Align::Middle
            } else {
                Align::Start
            },
            cell,
        }
    }

    /// [`Body::new`] with the `gap`, `align` and `valign` that `block`
    /// declares.
    pub(super) fn of(block: &Block<'_>, items: Vec<Widget<'a>>, flow: Flow) -> Self {
        let mut body = Self::new(items, flow);
        if let Some(gap) = field_f64(block, "gap") {
            body.gap = gap.max(0.0);
        }
        let align = |name| field_symbol(block, name).and_then(|s| Align::from_symbol(&s));
        body.align = align("align");
        body.valign = align("valign").unwrap_or(body.valign);
        body
    }

    /// Whether the body has a use for more width than its content needs.
    pub(super) fn is_elastic(&self) -> bool {
        self.align.is_some() || self.items.iter().any(|c| c.fill == Fill::Available)
    }

    /// The gaps along one axis with `count` items on it.
    fn gaps(&self, count: usize) -> f64 {
        self.gap * count.saturating_sub(1) as f64
    }

    /// The size the content needs.
    pub(super) fn natural(&self) -> (f64, f64) {
        let widest = self.items.iter().map(|c| c.w).fold(0.0, f64::max);
        let tallest = self.items.iter().map(|c| c.h).fold(0.0, f64::max);
        match self.flow {
            Flow::Column => (
                widest,
                self.items.iter().map(|c| c.h).sum::<f64>() + self.gaps(self.items.len()),
            ),
            Flow::Row => (
                self.items.iter().map(|c| c.w).sum::<f64>() + self.gaps(self.items.len()),
                tallest,
            ),
            Flow::Grid(cols) => {
                let rows = self.grid_rows(cols);
                (
                    widest * cols as f64 + self.gaps(cols),
                    rows.last().map_or(0.0, |(y, h)| y + h),
                )
            }
        }
    }

    /// Each row of a grid: its offset and its height.
    fn grid_rows(&self, cols: usize) -> Vec<(f64, f64)> {
        let mut y = 0.0;
        self.items
            .chunks(cols)
            .map(|row| {
                let height = row.iter().map(|c| c.h).fold(0.0, f64::max);
                let top = y;
                y += height + self.gap;
                (top, height)
            })
            .collect()
    }

    /// Lay the widgets out in `width`: the ones that fill get their share
    /// of it, and every widget lays out its own content in turn.
    pub(super) fn stretch(&mut self, width: f64) {
        match self.flow {
            Flow::Column => {
                for item in &mut self.items {
                    let own = item.w;
                    item.set_width(if item.fill == Fill::Content {
                        own
                    } else {
                        own.max(width)
                    });
                }
            }
            Flow::Row => {
                let filling = self
                    .items
                    .iter()
                    .filter(|c| c.fill == Fill::Available)
                    .count();
                let spare = (width - self.natural().0).max(0.0);
                for item in &mut self.items {
                    let own = item.w;
                    item.set_width(if item.fill == Fill::Available {
                        own + spare / filling as f64
                    } else {
                        own
                    });
                }
            }
            Flow::Grid(cols) => {
                let share = (width - self.gaps(cols)) / cols as f64;
                self.cell = self.items.iter().map(|c| c.w).fold(share, f64::max);
                for item in &mut self.items {
                    let own = item.w;
                    item.set_width(if item.fill == Fill::Content {
                        own
                    } else {
                        self.cell
                    });
                }
            }
        }
    }

    /// Where each widget goes, from the top left corner of a box of this
    /// size.
    pub(super) fn offsets(&self, width: f64, height: f64) -> Vec<(f64, f64)> {
        let align = self.align.unwrap_or(Align::Start);
        let (own_w, own_h) = self.natural();
        match self.flow {
            Flow::Column => {
                let mut y = self.valign.offset(height, own_h);
                self.items
                    .iter()
                    .map(|item| {
                        let at = (align.offset(width, item.w), y);
                        y += item.h + self.gap;
                        at
                    })
                    .collect()
            }
            Flow::Row => {
                let mut x = align.offset(width, own_w);
                let spread = if align == Align::Between && self.items.len() > 1 {
                    (width - own_w).max(0.0) / (self.items.len() - 1) as f64
                } else {
                    0.0
                };
                self.items
                    .iter()
                    .map(|item| {
                        let at = (x, self.valign.offset(height, item.h));
                        x += item.w + self.gap + spread;
                        at
                    })
                    .collect()
            }
            Flow::Grid(cols) => {
                let rows = self.grid_rows(cols);
                self.items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let (y, row_h) = rows[i / cols];
                        let x = (i % cols) as f64 * (self.cell + self.gap);
                        (
                            x + align.offset(self.cell, item.w),
                            y + self.valign.offset(row_h, item.h),
                        )
                    })
                    .collect()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, sized};
    use super::*;

    /// A row, column or grid of blank widgets of these widths, 20 high.
    fn body(widths: &[f64], flow: Flow) -> Body<'static> {
        let items = widths
            .iter()
            .map(|w| sized(Kind::Blank, *w, 20.0))
            .collect();
        Body::new(items, flow)
    }

    #[test]
    fn grid_dimensions_round_up_rows() {
        // 5 items / 2 cols → 3 rows.
        let (w, h) = body(&[40.0; 5], Flow::Grid(2)).natural();
        assert_eq!(w, 40.0 * 2.0 + GAP);
        assert_eq!(h, 20.0 * 3.0 + GAP * 2.0);
    }

    #[test]
    fn a_row_shares_the_spare_width_between_the_widgets_that_fill() {
        let mut row = body(&[40.0, 40.0, 40.0], Flow::Row);
        row.items[0].fill = Fill::Available;
        row.items[2].fill = Fill::Available;
        row.stretch(120.0 + 2.0 * ROW_GAP + 60.0);
        let widths: Vec<f64> = row.items.iter().map(|c| c.w).collect();
        assert_eq!(widths, [70.0, 40.0, 70.0]);
    }

    #[test]
    fn a_column_gives_its_width_to_the_widgets_that_fill() {
        let mut column = body(&[40.0, 40.0], Flow::Column);
        column.items[1].fill = Fill::Available;
        column.stretch(200.0);
        assert_eq!(column.items[0].w, 40.0);
        assert_eq!(column.items[1].w, 200.0);
    }

    #[test]
    fn alignment_moves_a_row_and_spreads_it() {
        let mut row = body(&[40.0, 40.0], Flow::Row);
        row.align = Some(Align::End);
        assert_eq!(row.offsets(200.0, 20.0)[1].0, 160.0);
        row.align = Some(Align::Between);
        assert_eq!(row.offsets(200.0, 20.0)[0].0, 0.0);
        assert_eq!(row.offsets(200.0, 20.0)[1].0, 160.0);
    }

    #[test]
    fn content_wider_than_the_box_starts_at_its_edge() {
        let mut row = body(&[40.0, 40.0], Flow::Row);
        row.align = Some(Align::Middle);
        row.stretch(30.0);
        assert_eq!(row.offsets(30.0, 20.0)[0], (0.0, 0.0));
    }
}
