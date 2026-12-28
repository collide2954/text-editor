//! The panes of the window. They are the ends of a tree, and each other node of the tree divides an
//! area into two parts.

use serde::{Deserialize, Serialize};

use crate::terminal::height;

/// The rows between two panes, which are for the mode line of the upper one and for the space.
const SEAM: usize = 2;
/// The rows and the cells that a new split leaves for each pane.
const ROOM: [usize; 2] = [3, 20];

/// The number of a pane with a file. A number is not used again for another pane.
pub type PaneId = u32;

/// The content of a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    File(PaneId),
    /// The terminal, a read-only document, or the completions of a prompt.
    Tool,
}

impl Default for Slot {
    fn default() -> Self {
        Self::File(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Direction {
    Below,
    /// To the right.
    Beside,
}

/// The size of the second part of a split.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Share {
    /// Half of the area. The tool pane below other panes is only as high as its content needs.
    #[default]
    Even,
    /// A part of the rows or the cells. It keeps its ratio when the window gets another size.
    Part { second: usize, of: usize },
}

impl Share {
    fn of(self, total: usize) -> usize {
        match self {
            Self::Even => total / 2,
            // A stored session can have any numbers.
            Self::Part { second, of } => {
                total.saturating_mul(second).saturating_add(of / 2) / of.max(1)
            }
        }
    }
}

/// A tree of panes with their contents.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Node<T> {
    Pane(T),
    Split { direction: Direction, share: Share, parts: Box<[Self; 2]> },
}

impl<T> Node<T> {
    /// Replaces the content of each pane. The neighbor of a pane without new content gets its space.
    pub fn filter_map<U>(self, change: &mut impl FnMut(T) -> Option<U>) -> Option<Node<U>> {
        match self {
            Self::Pane(content) => change(content).map(Node::Pane),
            Self::Split { direction, share, parts } => {
                let [first, second] = *parts;
                match (first.filter_map(change), second.filter_map(change)) {
                    (Some(first), Some(second)) => {
                        Some(Node::Split { direction, share, parts: Box::new([first, second]) })
                    }
                    (first, second) => first.or(second),
                }
            }
        }
    }
}

impl Node<Slot> {
    const fn split(direction: Direction, parts: Box<[Self; 2]>) -> Self {
        Self::Split { direction, share: Share::Even, parts }
    }

    fn add_slots(&self, slots: &mut Vec<Slot>) {
        match self {
            Self::Pane(slot) => slots.push(*slot),
            Self::Split { parts, .. } => parts.iter().for_each(|part| part.add_slots(slots)),
        }
    }

    fn slots(&self) -> Vec<Slot> {
        let mut slots = Vec::new();
        self.add_slots(&mut slots);
        slots
    }

    fn find(&mut self, slot: Slot) -> Option<&mut Self> {
        match self {
            Self::Pane(own) => (*own == slot).then_some(self),
            Self::Split { parts, .. } => parts.iter_mut().find_map(|part| part.find(slot)),
        }
    }

    /// Returns the split that has a pane as one of its two parts.
    fn parent(&mut self, slot: Slot) -> Option<&mut Self> {
        let Self::Split { parts, .. } = &*self else { return None };
        if parts.iter().any(|part| matches!(part, Self::Pane(own) if *own == slot)) {
            return Some(self);
        }
        let Self::Split { parts, .. } = self else { return None };
        parts.iter_mut().find_map(|part| part.parent(slot))
    }

    /// Returns the smallest rows or cells of the area, with those between the panes.
    fn least(&self, along: Direction, room: usize, seam: usize) -> usize {
        match self {
            Self::Pane(_) => room,
            Self::Split { direction, parts, .. } => {
                let [first, second] = &**parts;
                let (first, second) =
                    (first.least(along, room, seam), second.least(along, room, seam));
                if *direction == along { first + seam + second } else { first.max(second) }
            }
        }
    }

    /// Returns the number of panes next to each other in a direction.
    fn count(&self, along: Direction) -> usize {
        match self {
            Self::Split { direction, parts, .. } if *direction == along => {
                parts.iter().map(|part| part.count(along)).sum()
            }
            _ => 1,
        }
    }

    fn balance(&mut self) {
        if let Self::Split { direction, share, parts } = self {
            let [first, second] = parts.each_ref().map(|part| part.count(*direction));
            // The tool pane keeps the height of its content.
            *share = if first == second || parts[1] == Self::Pane(Slot::Tool) {
                Share::Even
            } else {
                Share::Part { second, of: first + second }
            };
            parts.iter_mut().for_each(Self::balance);
        }
    }

    fn fits_tool(&self) -> bool {
        match self {
            Self::Pane(_) => false,
            Self::Split { direction, share, parts } => {
                let is_own = *direction == Direction::Below && *share == Share::Even;
                is_own && parts[1] == Self::Pane(Slot::Tool) || parts.iter().any(Self::fits_tool)
            }
        }
    }

    /// Returns the split with this number, counted from the root of the tree.
    fn share(&mut self, number: &mut usize) -> Option<&mut Share> {
        let Self::Split { share, parts, .. } = self else { return None };
        if *number == 0 {
            return Some(share);
        }
        *number -= 1;
        parts.iter_mut().find_map(|part| part.share(number))
    }
}

/// The size of an area in rows and cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub rows: usize,
    /// The rows without those that the list above the minibuffer covers.
    pub shown: usize,
    pub cells: usize,
}

/// The areas of the panes in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Pane {
        slot: Slot,
        extent: Extent,
    },
    Split {
        direction: Direction,
        /// The number of the split, for [`Panes::resize`].
        number: usize,
        extent: Extent,
        parts: Box<[Self; 2]>,
    },
}

impl Default for Layout {
    fn default() -> Self {
        Self::Pane { slot: Slot::default(), extent: Extent::default() }
    }
}

impl Layout {
    pub const fn extent(&self) -> Extent {
        let (Self::Pane { extent, .. } | Self::Split { extent, .. }) = self;
        *extent
    }

    /// Returns the size of a pane, or `None` if the window does not show it.
    pub fn find(&self, slot: Slot) -> Option<Extent> {
        match self {
            Self::Pane { slot: own, extent } => (*own == slot).then_some(*extent),
            Self::Split { parts, .. } => parts.iter().find_map(|part| part.find(slot)),
        }
    }

    /// Whether the tool pane is below all other panes, where it slides into the window.
    pub fn has_tool_below(&self) -> bool {
        matches!(self, Self::Split { direction: Direction::Below, parts, .. }
            if matches!(parts[1], Self::Pane { slot: Slot::Tool, .. }))
    }

    /// Returns the smallest rows of a pane at the lower end of the area.
    pub fn lowest_rows(&self) -> usize {
        match self {
            Self::Pane { extent, .. } => extent.rows,
            Self::Split { direction: Direction::Below, parts, .. } => parts[1].lowest_rows(),
            Self::Split { parts, .. } => parts[0].lowest_rows().min(parts[1].lowest_rows()),
        }
    }
}

/// The panes, and the one for the next file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Panes {
    root: Node<Slot>,
    /// The pane with the current file. It is not in the tree while the tool pane fills the window.
    pub current: PaneId,
    /// The highest number of a pane.
    last: PaneId,
    /// The cells between two panes next to each other. The window sets it for its theme.
    pub seam: usize,
}

impl Default for Panes {
    fn default() -> Self {
        Self { root: Node::Pane(Slot::default()), current: 0, last: 0, seam: 3 }
    }
}

impl Panes {
    /// Returns the panes from the top left to the bottom right.
    pub fn slots(&self) -> Vec<Slot> {
        self.root.slots()
    }

    pub fn has(&self, slot: Slot) -> bool {
        self.slots().contains(&slot)
    }

    /// Whether the tool pane is below all other panes, where it slides into the window.
    pub fn has_tool_below(&self) -> bool {
        matches!(&self.root, Node::Split { direction: Direction::Below, parts, .. }
            if parts[1] == Node::Pane(Slot::Tool))
    }

    /// Whether the tool pane is only as high as its content.
    pub fn fits_tool(&self) -> bool {
        self.root.fits_tool()
    }

    /// Returns the numbers of the panes with a file, without the current one.
    pub fn others(&self) -> impl Iterator<Item = PaneId> + use<> {
        let current = self.current;
        self.slots().into_iter().filter_map(move |slot| match slot {
            Slot::File(pane) if pane != current => Some(pane),
            _ => None,
        })
    }

    /// Returns the pane after another one, or the first one after the last.
    pub fn after(&self, slot: Slot) -> Slot {
        let slots = self.slots();
        let at = slots.iter().position(|own| *own == slot);
        at.map_or(slots[0], |at| slots[(at + 1) % slots.len()])
    }

    /// Divides a pane into two equal parts, and returns the number of the new second one.
    pub fn split(&mut self, slot: Slot, direction: Direction) -> PaneId {
        self.last += 1;
        self.put(slot, direction, Slot::File(self.last));
        self.last
    }

    /// Divides a pane, and returns the number of the new one below it. The new one has `rows` of `all`
    /// rows.
    pub fn split_off(&mut self, slot: Slot, rows: usize, all: usize) -> PaneId {
        let pane = self.split(slot, Direction::Below);
        if let Some(Node::Split { share, .. }) = self.root.parent(Slot::File(pane)) {
            *share = Share::Part { second: rows.min(all / 2), of: all.saturating_sub(SEAM) };
        }
        pane
    }

    fn put(&mut self, slot: Slot, direction: Direction, new: Slot) {
        if let Some(node) = self.root.find(slot) {
            *node = Node::split(direction, Box::new([Node::Pane(slot), Node::Pane(new)]));
        }
    }

    /// Adds the current file to the window beside or below the tool pane.
    pub fn put_current(&mut self, direction: Direction) {
        self.put(Slot::Tool, direction, Slot::File(self.current));
    }

    /// Adds the pane of the current file above all others.
    pub fn add_current(&mut self) {
        self.add(Slot::File(self.current), true);
    }

    /// Adds the tool pane below all others.
    pub fn add_tool(&mut self) {
        self.add(Slot::Tool, false);
    }

    fn add(&mut self, slot: Slot, is_first: bool) {
        let old = std::mem::replace(&mut self.root, Node::Pane(slot));
        let new = Node::Pane(slot);
        let parts = if is_first { [new, old] } else { [old, new] };
        self.root = Node::split(Direction::Below, Box::new(parts));
    }

    /// Closes a pane, unless it is the only one. Returns the one that gets its focus.
    pub fn close(&mut self, slot: Slot) -> Option<Slot> {
        let slots = self.slots();
        let at = slots.iter().position(|own| *own == slot)?;
        let next = if at == 0 { slots.get(1) } else { slots.get(at - 1) };
        let next = *next?;
        self.root = self.root.clone().filter_map(&mut |own| (own != slot).then_some(own))?;
        Some(next)
    }

    /// Closes all panes but one.
    pub fn close_others(&mut self, slot: Slot) {
        self.root = Node::Pane(slot);
    }

    /// Returns the tree of the panes with a file, for the stored session.
    pub fn stored<T>(&self, mut content: impl FnMut(PaneId) -> Option<T>) -> Option<Node<T>> {
        self.root.clone().filter_map(&mut |slot| match slot {
            Slot::File(pane) => content(pane),
            Slot::Tool => None,
        })
    }

    /// Replaces all panes with the ones of a stored session, and returns their new numbers and their
    /// contents.
    pub fn restore<T>(&mut self, tree: Node<T>) -> Vec<(PaneId, T)> {
        let mut contents = Vec::new();
        let root = tree.filter_map(&mut |content| {
            self.last += 1;
            contents.push((self.last, content));
            Some(Slot::File(self.last))
        });
        self.root = root.unwrap_or(Node::Pane(Slot::File(self.current)));
        contents
    }

    /// Makes the panes in each row and in each column equally large.
    pub fn balance(&mut self) {
        self.root.balance();
    }

    /// Moves the border between the parts of a split. `second` is the new size of the second part, and
    /// `of` that of both.
    pub fn resize(&mut self, mut number: usize, second: usize, of: usize) {
        if let Some(share) = self.root.share(&mut number) {
            *share = Share::Part { second, of };
        }
    }

    /// Whether a pane of this size has room for two.
    pub const fn has_room(&self, extent: Extent, direction: Direction) -> bool {
        let [rows, cells] = ROOM;
        match direction {
            Direction::Below => extent.rows >= 2 * rows + SEAM,
            Direction::Beside => extent.cells >= 2 * cells + self.seam,
        }
    }

    /// Returns the areas of the panes. `tool` is the height of the content of the tool pane. A window
    /// that is too small for all panes shows only the one with the focus.
    pub fn layout(&self, extent: Extent, tool: usize, focus: Slot) -> Layout {
        let mut number = 0;
        let all = self.arrange(&self.root, extent, tool, &mut number);
        all.unwrap_or(Layout::Pane { slot: focus, extent })
    }

    fn arrange(
        &self,
        node: &Node<Slot>,
        extent: Extent,
        tool: usize,
        number: &mut usize,
    ) -> Option<Layout> {
        let (direction, share, parts) = match node {
            Node::Pane(slot) => return Some(Layout::Pane { slot: *slot, extent }),
            Node::Split { direction, share, parts } => (*direction, *share, parts),
        };
        let own = *number;
        *number += 1;
        let [first, second] = &**parts;
        let is_below = direction == Direction::Below;
        let (all, seam, room) = if is_below {
            (extent.rows, SEAM, ROOM[0])
        } else {
            (extent.cells, self.seam, ROOM[1])
        };
        let total = all.checked_sub(seam)?;
        // The rows of a pane can be fewer than those of a new split, but the cells cannot.
        let least = if is_below { 1 } else { room };
        let least = [first, second].map(|part| part.least(direction, least, seam));
        let most = total.checked_sub(least[0]).filter(|most| *most >= least[1])?;
        let has_content = is_below && share == Share::Even && *second == Node::Pane(Slot::Tool);
        let size = if has_content { tool.min(height(extent.rows)) } else { share.of(total) };
        let size = size.clamp(least[1], most);
        let extents = if is_below {
            let covered = extent.rows - extent.shown;
            let shown = size.saturating_sub(covered).max(least[1]);
            let above = extent.shown.saturating_sub(shown + SEAM).max(1).min(total - size);
            [(total - size, above), (size, shown)].map(|(rows, shown)| Extent {
                rows,
                shown,
                ..extent
            })
        } else {
            [total - size, size].map(|cells| Extent { cells, ..extent })
        };
        let first = self.arrange(first, extents[0], tool, number)?;
        let second = self.arrange(second, extents[1], tool, number)?;
        Some(Layout::Split { direction, number: own, extent, parts: Box::new([first, second]) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Extent = Extent { rows: 40, shown: 40, cells: 123 };

    /// Returns the rows and the cells of each pane.
    fn sizes(panes: &Panes, extent: Extent) -> Vec<(Slot, usize, usize)> {
        let layout = panes.layout(extent, 100, Slot::File(panes.current));
        let slots = panes.slots().into_iter();
        slots
            .filter_map(|slot| layout.find(slot).map(|extent| (slot, extent.shown, extent.cells)))
            .collect()
    }

    fn file(pane: PaneId) -> Slot {
        Slot::File(pane)
    }

    #[test]
    fn a_split_divides_a_pane_into_equal_parts() {
        let mut panes = Panes::default();
        assert_eq!(sizes(&panes, WINDOW), [(file(0), 40, 123)]);
        assert_eq!(panes.split(file(0), Direction::Below), 1);
        assert_eq!(sizes(&panes, WINDOW), [(file(0), 19, 123), (file(1), 19, 123)]);
        assert_eq!(panes.split(file(0), Direction::Beside), 2);
        let parts = [(file(0), 19, 60), (file(2), 19, 60), (file(1), 19, 123)];
        assert_eq!(sizes(&panes, WINDOW), parts);
        assert_eq!(panes.others().collect::<Vec<_>>(), [2, 1]);
    }

    #[test]
    fn the_focus_moves_through_all_panes() {
        let mut panes = Panes::default();
        assert_eq!(panes.after(file(0)), file(0));
        panes.split(file(0), Direction::Below);
        panes.split(file(0), Direction::Beside);
        panes.add_tool();
        let mut slot = file(0);
        for next in [file(2), file(1), Slot::Tool, file(0)] {
            slot = panes.after(slot);
            assert_eq!(slot, next);
        }
    }

    #[test]
    fn a_closed_pane_leaves_its_area_to_its_neighbor() {
        let mut panes = Panes::default();
        assert_eq!(panes.close(file(0)), None);
        panes.split(file(0), Direction::Below);
        panes.split(file(1), Direction::Beside);
        assert_eq!(panes.close(file(2)), Some(file(1)));
        assert_eq!(sizes(&panes, WINDOW), [(file(0), 19, 123), (file(1), 19, 123)]);
        assert_eq!(panes.close(file(0)), Some(file(1)));
        assert_eq!(sizes(&panes, WINDOW), [(file(1), 40, 123)]);
        assert_eq!(panes.close(file(1)), None);
        // The number of a closed pane does not come back.
        assert_eq!(panes.split(file(1), Direction::Below), 3);
        panes.close_others(file(3));
        assert_eq!(panes.slots(), [file(3)]);
    }

    #[test]
    fn the_tool_pane_below_is_as_high_as_its_content() {
        let mut panes = Panes::default();
        panes.add_tool();
        let rows = |panes: &Panes, tool, extent| {
            let layout = panes.layout(extent, tool, file(0));
            assert!(layout.has_tool_below());
            [file(0), Slot::Tool].map(|slot| layout.find(slot).unwrap().shown)
        };
        assert_eq!(rows(&panes, 100, WINDOW), [22, 16]);
        assert_eq!(rows(&panes, 5, WINDOW), [33, 5]);
        // The list above the minibuffer takes its rows from the lowest pane first.
        let covered = Extent { shown: 34, ..WINDOW };
        assert_eq!(rows(&panes, 100, covered), [22, 10]);
        assert_eq!(rows(&panes, 5, covered), [31, 1]);
        // A border that the user has moved does not depend on the content.
        panes.resize(0, 19, 38);
        assert_eq!(rows(&panes, 5, WINDOW), [19, 19]);
        assert_eq!(rows(&panes, 5, Extent { rows: 22, shown: 22, ..WINDOW }), [10, 10]);
    }

    #[test]
    fn the_list_above_the_minibuffer_covers_all_panes_at_the_lower_edge() {
        let mut panes = Panes::default();
        panes.split(file(0), Direction::Beside);
        panes.split(file(0), Direction::Below);
        let covered = Extent { shown: 34, ..WINDOW };
        let parts = [(file(0), 19, 60), (file(2), 13, 60), (file(1), 34, 60)];
        assert_eq!(sizes(&panes, covered), parts);
        assert_eq!(panes.layout(covered, 0, file(0)).lowest_rows(), 19);
    }

    #[test]
    fn a_moved_border_keeps_its_ratio() {
        let mut panes = Panes::default();
        panes.split(file(0), Direction::Beside);
        panes.split(file(1), Direction::Below);
        panes.resize(0, 40, 120);
        panes.resize(1, 9, 38);
        let parts = [(file(0), 40, 80), (file(1), 29, 40), (file(2), 9, 40)];
        assert_eq!(sizes(&panes, WINDOW), parts);
        let wide = sizes(&panes, Extent { cells: 243, ..WINDOW });
        assert_eq!(wide[0], (file(0), 40, 160));
        // No pane gets too small.
        panes.resize(0, 1, 120);
        assert_eq!(sizes(&panes, WINDOW)[1], (file(1), 29, 20));
        panes.resize(0, 119, 120);
        assert_eq!(sizes(&panes, WINDOW)[0], (file(0), 40, 20));
    }

    #[test]
    fn balanced_panes_are_equally_large() {
        let mut panes = Panes::default();
        panes.split(file(0), Direction::Beside);
        panes.split(file(1), Direction::Beside);
        panes.split(file(1), Direction::Below);
        let cells = |panes: &Panes| {
            sizes(panes, WINDOW).into_iter().map(|(_, _, cells)| cells).collect::<Vec<_>>()
        };
        assert_eq!(cells(&panes), [60, 29, 29, 28]);
        panes.balance();
        assert_eq!(cells(&panes), [40, 39, 39, 38]);
    }

    #[test]
    fn a_small_window_shows_only_the_pane_with_the_focus() {
        let mut panes = Panes::default();
        panes.split(file(0), Direction::Beside);
        let narrow = Extent { cells: 42, ..WINDOW };
        assert!(!panes.has_room(narrow, Direction::Beside));
        assert!(panes.has_room(narrow, Direction::Below));
        for slot in [file(0), file(1)] {
            let layout = panes.layout(narrow, 0, slot);
            assert_eq!(layout, Layout::Pane { slot, extent: narrow });
        }
        assert_eq!(sizes(&panes, Extent { cells: 43, ..WINDOW }).len(), 2);
    }

    #[test]
    fn the_file_comes_back_above_a_tool_pane_that_fills_the_window() {
        let mut panes = Panes::default();
        panes.add_tool();
        panes.close_others(Slot::Tool);
        assert!(!panes.has(file(0)));
        panes.add_current();
        assert_eq!(panes.slots(), [file(0), Slot::Tool]);
        panes.close_others(Slot::Tool);
        panes.put_current(Direction::Beside);
        assert_eq!(panes.slots(), [Slot::Tool, file(0)]);
        assert!(!panes.layout(WINDOW, 9, file(0)).has_tool_below());
    }
}
