//! The areas of the panes in the window.

use iced::{Point, Rectangle, Size};
use text_editor_window::{Direction, Layout, Slot};

use super::{EDGE, Page, Space, float, whole};

/// The distances from a border at which the mouse takes hold of it: above and below it, and on both sides.
/// The row below it keeps most of its height for clicks in the text.
const HOLD: [f32; 3] = [6.0, 2.0, 5.0];

/// The areas of the window, relative to its top left corner.
#[derive(Debug)]
pub(super) struct Areas {
    pub(super) panes: Vec<PaneArea>,
    pub(super) borders: Vec<Border>,
    /// The minibuffer and the list above it.
    pub(super) bottom: Rectangle,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PaneArea {
    pub(super) slot: Slot,
    /// The rows, without the space around them.
    pub(super) rows: Rectangle,
    pub(super) mode: Rectangle,
}

/// The space between the two parts of a split.
#[derive(Clone, Copy, Debug)]
pub(super) struct Border {
    pub(super) split: usize,
    pub(super) direction: Direction,
    pub(super) area: Rectangle,
    /// The lower or the right end of the second part.
    end: f32,
    /// The rows or the cells of the second part, and of both.
    pub(super) sizes: [usize; 2],
}

impl Space {
    /// Returns the area of all panes. `guide` is the number of rows in the list above the minibuffer.
    fn all(&self, size: Size, guide: usize) -> Rectangle {
        let Self { gap, bar, line, .. } = *self;
        let height = size.height - 2.0 * gap - bar - float(guide) * line;
        Rectangle { x: gap, y: gap, width: size.width - 2.0 * gap, height }
    }

    /// Returns the area of the rows in a window with one pane.
    pub(super) fn whole(&self, size: Size) -> Rectangle {
        self.pane(Slot::Tool, self.all(size, 0)).rows
    }

    /// Returns the height of a pane with this many rows and its mode line.
    pub(super) fn height(&self, rows: usize) -> f32 {
        self.pad + float(rows) * self.line + self.mode
    }

    /// Returns the width of a pane with this many cells.
    fn width(&self, cells: usize, advance: f32) -> f32 {
        2.0 * (self.pad + EDGE) + float(cells) * advance
    }

    /// Returns the space between two panes next to each other. Without a gap, this is a line.
    const fn beside(&self) -> f32 {
        self.gap.max(1.0)
    }

    /// Returns the number of cells of a pane that a second pane next to it takes for its edges, and for the
    /// space between both.
    pub(super) fn seam(&self, advance: f32, scale: f32) -> usize {
        // A pane starts at a whole pixel, so it can be wider by a part of one.
        whole(((self.width(0, advance) + self.beside() + 1.0 / scale) / advance).ceil())
    }

    fn pane(&self, slot: Slot, card: Rectangle) -> PaneArea {
        let Self { pad, mode, .. } = *self;
        let end = card.y + card.height - mode;
        let (x, y) = (card.x + pad, card.y + pad);
        PaneArea {
            slot,
            rows: Rectangle { x, y, width: card.width - 2.0 * pad, height: end - y },
            mode: Rectangle { y: end, height: mode, ..card },
        }
    }
}

impl PaneArea {
    /// Returns the area with the space around the rows and the mode line.
    pub(super) const fn card(&self) -> Rectangle {
        let y = self.rows.y - (self.rows.x - self.mode.x);
        Rectangle { y, height: self.mode.y + self.mode.height - y, ..self.mode }
    }

    fn distance(&self, at: Point) -> f32 {
        let card = self.card();
        let beside = (card.x - at.x).max(at.x - card.x - card.width).max(0.0);
        beside + (card.y - at.y).max(at.y - card.y - card.height).max(0.0)
    }
}

impl Border {
    /// Whether the mouse can take hold of the border at a point.
    fn is_at(&self, at: Point) -> bool {
        let [above, below, beside] = HOLD;
        let Rectangle { x, y, width, height } = self.area;
        let area = match self.direction {
            Direction::Below => {
                Rectangle { y: y - above, height: height + above + below, ..self.area }
            }
            Direction::Beside => {
                Rectangle { x: x - beside, width: width + 2.0 * beside, ..self.area }
            }
        };
        area.contains(at)
    }

    /// Returns the size of the second part after the mouse has moved the border to a point.
    pub(super) fn second_at(&self, at: Point, space: &Space, advance: f32) -> usize {
        let second = match self.direction {
            Direction::Below => {
                let height = self.end - at.y - self.area.height / 2.0;
                (height - space.height(0)) / space.line
            }
            Direction::Beside => {
                let width = self.end - at.x - self.area.width / 2.0;
                (width - space.width(0, advance)) / advance
            }
        };
        whole(second.round().max(0.0)).min(self.sizes[1])
    }
}

impl Areas {
    pub(super) fn find(&self, slot: Slot) -> Option<&PaneArea> {
        self.panes.iter().find(|own| own.slot == slot)
    }

    /// Returns the pane at a point, or the nearest one. The minibuffer is not a part of a pane.
    pub(super) fn at(&self, at: Point) -> Option<&PaneArea> {
        // The first pixel after an edge belongs to the pane that starts there.
        let panes = self.panes.iter().rev().filter(|_| at.y < self.bottom.y);
        panes.min_by(|one, other| one.distance(at).total_cmp(&other.distance(at)))
    }

    pub(super) fn border(&self, at: Point) -> Option<&Border> {
        self.borders.iter().find(|border| border.is_at(at))
    }
}

impl Page<'_> {
    /// Returns the areas of the window. `hidden` is the part of the pane below all others that is below
    /// the edge of the window, while this pane opens or closes.
    pub(super) fn areas(&self, size: Size, advance: f32, hidden: f32) -> Areas {
        let space = &self.look.space;
        let mut card = space.all(size, self.screen.guide.len());
        let (y, height) = (card.y + card.height, size.height - space.gap - card.y - card.height);
        let bottom =
            Rectangle { x: card.x + space.pad, y, width: card.width - 2.0 * space.pad, height };
        let mut areas = Areas { panes: Vec::new(), borders: Vec::new(), bottom };
        if let Some(rows) = self.leaving_rows() {
            let own = space.height(rows);
            card.height -= own + space.gap - hidden;
            let own = Rectangle { y: card.y + card.height + space.gap, height: own, ..card };
            areas.panes.push(space.pane(Slot::Tool, own));
            self.arrange(&self.screen.layout, card, advance, 0.0, &mut areas);
        } else {
            self.arrange(&self.screen.layout, card, advance, hidden, &mut areas);
        }
        areas
    }

    /// Adds the areas of the panes in a card. A second part has exactly the size of its rows and cells, and
    /// the first one has the rest.
    fn arrange(
        &self,
        layout: &Layout,
        card: Rectangle,
        advance: f32,
        hidden: f32,
        areas: &mut Areas,
    ) {
        let space = &self.look.space;
        let (direction, split, parts) = match layout {
            Layout::Pane { slot, .. } => {
                areas.panes.push(space.pane(*slot, card));
                return;
            }
            Layout::Split { direction, number, parts, .. } => (*direction, *number, parts),
        };
        let [first, second] = parts.each_ref().map(Layout::extent);
        let (cards, area, end, sizes) = match direction {
            Direction::Below => {
                let height = space.height(second.shown);
                let y = card.y + card.height - height + hidden;
                let above = Rectangle { height: y - space.gap - card.y, ..card };
                let area = Rectangle { y: y - space.gap, height: space.gap, ..card };
                let below = Rectangle { y, height, ..card };
                let sizes = [second.shown, first.shown + second.shown];
                ([above, below], area, card.y + card.height, sizes)
            }
            Direction::Beside => {
                let end = card.x + card.width;
                let x = end - space.width(second.cells, advance);
                let x = (x * self.scale).floor() / self.scale;
                let width = space.beside();
                let left = Rectangle { width: x - width - card.x, ..card };
                let area = Rectangle { x: x - width, width, ..card };
                let right = Rectangle { x, width: end - x, ..card };
                ([left, right], area, end, [second.cells, first.cells + second.cells])
            }
        };
        areas.borders.push(Border { split, direction, area, end, sizes });
        for (part, card) in parts.iter().zip(cards) {
            self.arrange(part, card, advance, 0.0, areas);
        }
    }
}
