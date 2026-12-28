//! The mode line of a plugin.

use iced::border::{self, Radius};
use iced::{Color, Rectangle};
use text_editor_window::{
    Field, ModeField, ModeFill, ModeItem, ModeLine, ModeLineFile, ModeSpace, ModeTone, cells,
    cut_start,
};

use super::{Brush, Draw, EDGE, Grays, Look, SIZE, cut_middle, float, whole};

/// The fewest cells of a shortened folder. A folder with less room disappears.
const LEAST_FOLDER: usize = 12;
/// The fewest cells of a name while other fields still have room.
const LEAST_NAME: usize = 24;
/// The fewest cells of a name beside a field that no list lets disappear, such as the errors.
const LAST_NAME: usize = 8;

/// The cells between two fields in the mode line of Emacs.
pub(super) const GAP: usize = 2;

/// The fields that the mode line of Emacs leaves out if they do not fit, the most important one first.
/// The servers that are ready come after all of them, because the others show a problem or that the
/// results are incomplete.
const OPTIONAL: [ModeField; 7] = [
    ModeField::Servers,
    ModeField::Counts,
    ModeField::Notes,
    ModeField::Place,
    ModeField::Branch,
    ModeField::Part,
    ModeField::Language,
];

/// Returns the position of a field in the order of importance. The fields at 0 always stay.
fn rank(Field { field, server, .. }: &Field) -> usize {
    match field {
        ModeField::Changed | ModeField::Name | ModeField::Editing => 0,
        ModeField::Errors => 1,
        _ if server.as_ref().is_some_and(|server| server.state.is_none()) => OPTIONAL.len() + 2,
        _ => OPTIONAL.iter().position(|other| other == field).unwrap_or(OPTIONAL.len()) + 2,
    }
}

/// Returns the fields of the mode line of Emacs that fit into `room` cells. The name gets shorter for
/// the errors, but only a very long one does for the other fields.
pub(super) fn fitting(mode: &ModeLine, room: usize) -> Vec<Field> {
    let name = cells(&mode.name);
    let mut used = 0;
    let mut fields: Vec<_> = mode.fields().into_iter().map(|field| (field, false)).collect();
    for step in 0..=OPTIONAL.len() + 2 {
        let least = name.min(if step < 2 { LAST_NAME } else { LEAST_NAME });
        for (field, is_kept) in fields.iter_mut().filter(|(field, _)| rank(field) == step) {
            let is_name = field.field == ModeField::Name;
            let width = if is_name { 0 } else { cells(&field.text) + GAP };
            if step == 0 || used + width + least <= room {
                *is_kept = true;
                used += width;
            }
        }
    }
    let kept = fields.into_iter().filter_map(|(field, is_kept)| is_kept.then_some(field));
    let mut kept: Vec<_> = kept.collect();
    if let Some(name) = kept.iter_mut().find(|field| field.field == ModeField::Name) {
        name.text = cut_middle(&name.text, room.saturating_sub(used).max(1));
    }
    kept
}

/// A string in a mode line.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    field: ModeField,
    text: String,
    tone: ModeTone,
    is_bold: bool,
    /// The number of its group on its side.
    group: usize,
}

/// The pieces at both ends and in the middle.
struct Parts([Vec<Piece>; 3]);

impl Parts {
    fn new(file: &ModeLineFile, mode: &ModeLine, keys: &str) -> Self {
        Self([&file.left, &file.center, &file.right].map(|groups| pieces(groups, mode, keys)))
    }

    fn width(&self, advance: f32, space: ModeSpace) -> f32 {
        let filled = self.0.iter().filter(|side| !side.is_empty());
        let widths = filled.clone().map(|side| width(side, advance, space));
        widths.sum::<f32>() + f32::from(space.gap) * float(filled.count().saturating_sub(1))
    }

    fn find(&mut self, field: ModeField) -> Option<&mut Piece> {
        self.0.iter_mut().flatten().find(|piece| piece.field == field)
    }

    /// Shortens the mode line to a width. The name is the last field that stays.
    fn fit(&mut self, file: &ModeLineFile, room: f32, advance: f32) {
        for field in &file.narrow {
            let over = self.over(room, advance, file.space);
            if over == 0 {
                return;
            }
            match field {
                ModeField::Name => self.shorten_name(over, LEAST_NAME),
                ModeField::Folder if self.shorten_folder(over) => return,
                _ => self.keep(|piece| piece.field != *field),
            }
        }
        let name = self.find(ModeField::Name).map_or(0, |name| cells(&name.text));
        if name.saturating_sub(self.over(room, advance, file.space)) < name.min(LAST_NAME) {
            self.keep(|piece| {
                matches!(piece.field, ModeField::Name | ModeField::Changed | ModeField::Editing)
            });
        }
        self.shorten_name(self.over(room, advance, file.space), 1);
    }

    /// Returns the number of cells that do not fit.
    fn over(&self, room: f32, advance: f32, space: ModeSpace) -> usize {
        // The sum of many widths can be a little too large.
        whole(((self.width(advance, space) - room) / advance - 0.01).ceil().max(0.0))
    }

    fn keep(&mut self, is_kept: impl Fn(&Piece) -> bool) {
        self.0.iter_mut().for_each(|side| side.retain(&is_kept));
    }

    fn shorten_name(&mut self, over: usize, least: usize) {
        if let Some(name) = self.find(ModeField::Name) {
            let room = cells(&name.text).saturating_sub(over).max(least);
            name.text = cut_middle(&name.text, room);
        }
    }

    /// Removes the start of the folder, or returns `false` if not enough of it would be left.
    fn shorten_folder(&mut self, over: usize) -> bool {
        let Some(folder) = self.find(ModeField::Folder) else { return false };
        let room = cells(&folder.text).saturating_sub(over);
        if room >= LEAST_FOLDER {
            folder.text = cut_start(&folder.text, room);
        }
        room >= LEAST_FOLDER
    }
}

fn pieces(groups: &[Vec<ModeItem>], mode: &ModeLine, keys: &str) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut group = 0;
    for items in groups {
        group += 1;
        for item in items {
            for (index, (text, tone)) in mode.field(item, keys).into_iter().enumerate() {
                // Each value of a field with several values is a group.
                group += usize::from(index > 0);
                pieces.push(Piece { field: item.field, text, tone, is_bold: item.bold, group });
            }
        }
    }
    pieces
}

/// Returns the space between two adjacent pieces.
fn between(first: &Piece, second: &Piece, space: ModeSpace) -> f32 {
    f32::from(if first.group == second.group { space.near } else { space.gap })
}

fn width(side: &[Piece], advance: f32, space: ModeSpace) -> f32 {
    let text: f32 = side.iter().map(|piece| float(cells(&piece.text)) * advance).sum();
    let gaps = side.iter().zip(side.iter().skip(1));
    text + gaps.map(|(first, second)| between(first, second, space)).sum::<f32>()
}

const fn fill(grays: &Grays, fill: ModeFill) -> Color {
    match fill {
        ModeFill::Page => grays.page,
        ModeFill::Bar => grays.bar,
        ModeFill::IdleBar => grays.idle_bar,
    }
}

impl<Renderer: Draw> Brush<'_, Renderer> {
    /// Draws a mode line in the current area. `corners` are those of the pane, and `ends` is set
    /// if other rows follow directly below.
    pub(super) fn draw_mode_line(
        &mut self,
        file: &ModeLineFile,
        (mode, keys): (&ModeLine, &str),
        corners: impl Into<Radius>,
        ends: bool,
    ) {
        let Look { grays, space, .. } = self.look;
        let Rectangle { width: all, height, .. } = self.area;
        let (size, gap) = (f32::from(file.space.text), f32::from(file.space.gap));
        let back = fill(grays, if mode.is_active { file.bar.active } else { file.bar.idle });
        let ink = self.look.on_bar(back);
        let margin = if file.bar.inset { space.pad } else { 0.0 };
        let bar =
            Rectangle { x: margin, y: 0.0, width: all - 2.0 * margin, height: height - margin };
        if margin > 0.0 {
            self.fill_round(Rectangle { x: 0.0, y: 0.0, width: all, height }, corners, grays.page);
            self.fill_round(bar, border::radius(space.round), back);
        } else {
            self.fill_round(bar, corners, back);
        }
        if file.bar.top {
            self.fill(0.0, 0.0, all, 1.0, grays.divider);
        }
        if ends {
            self.fill(0.0, height - 1.0, all, 1.0, grays.divider);
        }
        self.draw_edge(bar, true);
        let advance = self.advance * size / SIZE;
        let start = space.pad + EDGE;
        let room = all - 2.0 * start;
        let mut parts = Parts::new(file, mode, keys);
        parts.fit(file, room, advance);
        let [left, center, right] = parts.0;
        let [before, middle, after] =
            [&left, &center, &right].map(|side| width(side, advance, file.space));
        let beside = |width: f32| if width > 0.0 { width + gap } else { 0.0 };
        // The middle moves away from its place if one of the ends needs the space.
        let center_start = (room - middle) / 2.0;
        let center_start = center_start.min(room - middle - beside(after)).max(beside(before));
        let sides = [(left, 0.0), (center, center_start), (right, room - after)];
        for (side, offset) in sides {
            let mut x = start + offset;
            for (index, piece) in side.iter().enumerate() {
                let color = match piece.tone {
                    ModeTone::Text if mode.is_active => ink.text,
                    ModeTone::Text | ModeTone::Quiet => ink.quiet,
                    ModeTone::Accent => ink.accent,
                    ModeTone::Error => ink.error,
                    ModeTone::Warning => ink.warning,
                };
                self.write_small(&piece.text, piece.is_bold, size, x, bar.height, color);
                x += float(cells(&piece.text)) * advance;
                let Some(next) = side.get(index + 1) else { break };
                let space = between(piece, next, file.space);
                if file.bar.lines && piece.group != next.group {
                    let edge = self.look.space.edge;
                    let (x, height) = ((x + space / 2.0).floor(), bar.height - 2.0 * edge);
                    self.fill(x, edge, 1.0, height, grays.divider);
                }
                x += space;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use text_editor_window::{FileState, ServerMark};

    use super::*;

    const FILE: &str = r#"
        about = "A bar for a test"
        left = [
            [{ field = "editing" }],
            [{ field = "changed", text = "*" }, { field = "name" }, { field = "folder" }],
            [{ field = "errors", text = "{} errors" }, { field = "servers" }],
        ]
        right = [[{ field = "place" }], [{ field = "language" }]]
        narrow = ["folder", "name", "language", "place"]
        space = { height = 24, text = 12, gap = 18, near = 9 }
        bar = { active = "bar", idle = "idle-bar" }
    "#;
    const ADVANCE: f32 = 9.0;

    fn file() -> ModeLineFile {
        ModeLineFile::read(FILE).unwrap()
    }

    fn mode(name: &str) -> ModeLine {
        ModeLine {
            name: name.into(),
            folder: "~/projects/text-editor/src".into(),
            state: FileState { is_changed: true, ..FileState::default() },
            place: Some((40, 11)),
            language: "Rust".into(),
            errors: 2,
            ..ModeLine::default()
        }
    }

    /// The texts of a mode line with room for this many cells.
    fn shown(mode: &ModeLine, room: u16) -> String {
        let file = file();
        let mut parts = Parts::new(&file, mode, "");
        parts.fit(&file, f32::from(room) * ADVANCE, ADVANCE);
        let width = parts.width(ADVANCE, file.space);
        assert!(width <= f32::from(room) * ADVANCE + 0.1, "{width} in {room} cells");
        let texts: Vec<_> = parts.0.iter().flatten().map(|piece| piece.text.as_str()).collect();
        texts.join(" ")
    }

    /// Returns the mode line of Emacs in a window with this many cells.
    fn emacs(mode: &ModeLine, room: usize) -> String {
        let fields: Vec<_> = fitting(mode, room).into_iter().map(|field| field.text).collect();
        let line = fields.join("  ");
        assert!(cells(&line) <= room, "{line} is wider than {room} cells");
        line
    }

    #[test]
    fn the_mode_line_of_emacs_leaves_out_complete_fields() {
        let server = |program: &str, state| ServerMark {
            program: program.into(),
            state,
            is_off: state == Some("not running"),
        };
        let mode = ModeLine {
            signs: "U:**-".into(),
            part: "Bot".into(),
            branch: Some("main".into()),
            servers: vec![server("ty", None), server("ruff", Some("not running"))],
            ..mode("main.rs")
        };
        let whole =
            "U:**-  main.rs  Bot  (40,11)  Git:main  (Rust)  2 errors  [ty]  [ruff: not running]";
        assert_eq!(emacs(&mode, whole.len()), whole);
        for (room, line) in [
            (82, "U:**-  main.rs  Bot  (40,11)  Git:main  (Rust)  2 errors  [ruff: not running]"),
            (76, "U:**-  main.rs  Bot  (40,11)  Git:main  2 errors  [ty]  [ruff: not running]"),
            (68, "U:**-  main.rs  (40,11)  Git:main  2 errors  [ruff: not running]"),
            (60, "U:**-  main.rs  Bot  (40,11)  2 errors  [ruff: not running]"),
            (45, "U:**-  main.rs  2 errors  [ruff: not running]"),
            (44, "U:**-  main.rs  (40,11)  Git:main  2 errors"),
            (24, "U:**-  main.rs  2 errors"),
            (23, "U:**-  main.rs  (40,11)"),
            (12, "U:**-  \u{2026}n.rs"),
        ] {
            assert_eq!(emacs(&mode, room), line, "{room} cells");
        }
        // A long name makes room for the errors, and keeps more cells beside other fields.
        let long = ModeLine { name: "a-very-long-name-of-a-module.rs".into(), ..mode };
        assert_eq!(emacs(&long, 30), "U:**-  a-v\u{2026}module.rs  2 errors");
        assert_eq!(emacs(&long, 50), "U:**-  a-very-\u{2026}e-of-a-module.rs  (40,11)  2 errors");
        // Nothing is wider than the window at any width.
        for room in 8..120 {
            emacs(&long, room);
        }
    }

    #[test]
    fn a_narrow_mode_line_loses_its_fields_in_order() {
        let mode = mode("page.rs");
        for (room, expected) in [
            (90, "* page.rs ~/projects/text-editor/src 2 errors 40:11 Rust"),
            (50, "* page.rs \u{2026}/text-editor/src 2 errors 40:11 Rust"),
            (45, "* page.rs \u{2026}-editor/src 2 errors 40:11 Rust"),
            (44, "* page.rs 2 errors 40:11 Rust"),
            (30, "* page.rs 2 errors 40:11"),
            (20, "* page.rs 2 errors"),
            (18, "* page.rs"),
            (5, "* \u{2026}rs"),
        ] {
            assert_eq!(shown(&mode, room), expected);
        }
    }

    #[test]
    fn the_editing_mode_stays_in_a_narrow_window() {
        for (room, expected) in [
            (60_u16, "<N> * page.rs \u{2026}jects/text-editor/src 2 errors 40:11 Rust"),
            (30, "<N> * page.rs 2 errors"),
            (15, "<N> * page.rs"),
            (10, "<N> * \u{2026}rs"),
        ] {
            let mode = ModeLine { editing: Some("<N>".into()), ..mode("page.rs") };
            assert_eq!(shown(&mode, room), expected);
        }
    }

    #[test]
    fn a_long_name_leaves_room_for_the_other_fields() {
        let mode = mode("a-very-long-name-of-a-file-that-does-not-end.test.rs");
        assert_eq!(shown(&mode, 90).matches("that-does").count(), 1);
        assert_eq!(
            shown(&mode, 60),
            "* a-very-lon\u{2026}hat-does-not-end.test.rs 2 errors 40:11 Rust"
        );
        for room in 3..120 {
            assert!(shown(&mode, room).ends_with(['s', 't', '1', '\u{2026}']), "{room}");
        }
    }
}
