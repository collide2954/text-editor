mod areas;
mod button;
mod mode_line;

use std::ops::Range;
use std::sync::Arc;

use iced::advanced::image::{self, Handle, Image};
use iced::advanced::input_method::{self, InputMethod, Preedit, Purpose};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{Quad, Style};
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Text, Widget, mouse};
use iced::border::{self, Radius};
use iced::font::Weight;
use iced::gradient::Linear;
use iced::theme::Mode;
use iced::{
    Border, Color, Element, Event, Font, Length, Pixels, Point, Radians, Rectangle, Shadow, Size,
    Theme, Vector, color, keyboard, window,
};
use text_editor_window::{
    Cursor, DIGITS, DiffKind, DiffLine, Direction, DocumentationPane, Field, FilePane, Fringe, Gap,
    Hint, Hue, Icon, Key, Kind, ListPane, ModeField, ModeLine, ModeLineFile, ModeLinePlugin,
    Novelty, Number, Pane, PaneId, Picture, PictureRow, Rgb, Row, RowIcon, Screen, Scrollback,
    Slot, Swatch, TerminalPane, Theme as WindowTheme, ThemeColors, ThemeEdge, ThemeSpace, Tone,
    Version, cells, cut, cut_start,
};
use unicode_segmentation::UnicodeSegmentation;

use self::areas::{Areas, Border as PaneBorder, PaneArea};
use self::button::Touch;
use crate::keyboard::keys;
use crate::motion::{FRAME, Motion};

pub const FONT: Font = Font::with_name("Adwaita Mono");
const BOLD: Font = Font { weight: Weight::Bold, ..FONT };
/// The font that `cargo xtask icons` creates.
const ICONS: Font = Font::with_name("Text Editor Icons");
/// The font for emoji. The font of the system is often in a format that `swash` cannot draw, and
/// then the emoji stay empty.
const EMOJI: Font = Font::with_name("Noto Emoji");
/// The size at which an emoji is as wide as two cells.
const EMOJI_SIZE: f32 = 0.94 * SIZE;

const SIZE: f32 = 14.0;
/// Space between the edge of a pane and the text of a listing, a terminal or a mode line.
const EDGE: f32 = 8.0;
/// Width of the fringes, the strips with marks on the left and the right of the text.
const FRINGE: f32 = 12.0;
/// Space between the line numbers and the text, in cells.
const GAP: usize = 2;

/// The sizes of the window in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Space {
    /// Space between the panes, and between them and the edge of the window.
    gap: f32,
    /// Space between the edge of a pane and its rows, at the top and on both sides.
    pad: f32,
    /// Corner radius of a pane.
    corner: f32,
    /// Corner radius of a list and of the current line.
    round: f32,
    /// Height of a row.
    line: f32,
    /// Height of the minibuffer.
    bar: f32,
    /// Height of a mode line.
    mode: f32,
    /// Width of the shadow around the completion list.
    shadow: f32,
    /// Width of the beveled edges.
    edge: f32,
}

impl Space {
    /// Returns the space between the frame of the completion list and its rows. The corners of the
    /// frame and of the selected row have the same center.
    const fn rim(&self) -> f32 {
        if self.round > 0.0 { 4.0 } else { self.edge }
    }

    /// Returns the space above and below the text in a mode line.
    fn inset(&self) -> f32 {
        (self.bar - self.line) / 2.0
    }
}

/// The colors and the sizes of the window, in the dark or in the light version.
#[derive(Clone, Debug)]
pub struct Look {
    pub grays: Grays,
    /// The colors of the other version of a theme.
    other: Option<Grays>,
    pub space: Space,
    /// The mode line of a plugin, or `None` for the one of Emacs.
    pub mode_line: Option<Arc<ModeLineFile>>,
}

impl Look {
    /// Returns the look of a theme and of a mode line, or the ones without a plugin.
    pub fn new(
        theme: Option<&WindowTheme>,
        mode_line: Option<&ModeLinePlugin>,
        mode: Mode,
    ) -> Self {
        let is_light = mode == Mode::Light;
        let look = match theme {
            Some(WindowTheme { file, .. }) => {
                let (colors, other) =
                    if is_light { (&file.light, &file.dark) } else { (&file.dark, &file.light) };
                Self {
                    grays: colors.into(),
                    other: Some(other.into()),
                    space: file.space.into(),
                    mode_line: None,
                }
            }
            None if is_light => LIGHT.clone(),
            None => DARK.clone(),
        };
        match mode_line {
            Some(own) => look.with_mode_line(Arc::clone(&own.file)),
            None => look,
        }
    }

    fn with_mode_line(mut self, file: Arc<ModeLineFile>) -> Self {
        let Space { gap, pad, line, .. } = self.space;
        let below = if file.bar.inset { pad } else { 0.0 };
        // The window has this many rows for the mode line of a second pane, with the space above.
        self.space.mode = (f32::from(file.space.height) + below).min(2.0 * line - gap - pad);
        self.mode_line = Some(file);
        self
    }

    /// Returns the colors for the text on a mode line with this background. A dark mode line in the
    /// light version has the colors of the dark version, and the other way round.
    fn on_bar(&self, back: Color) -> &Grays {
        let contrast = |grays: &Grays| grays.text.relative_contrast(back);
        let other = self.other.as_ref().filter(|other| contrast(other) > contrast(&self.grays));
        other.unwrap_or(&self.grays)
    }
}

/// The colors of a beveled edge.
#[derive(Clone, Copy, Debug)]
struct Edge {
    lit: Color,
    shaded: Color,
}

/// The colors of the window: grays, and colors for the selection, diagnostics and code.
#[derive(Clone, Copy, Debug)]
pub struct Grays {
    /// The background between the panes.
    pub window: Color,
    pub page: Color,
    pub text: Color,
    quiet: Color,
    line: Color,
    selection: Color,
    /// The background of the matches of a search, and of the match at the cursor.
    found: Color,
    found_now: Color,
    bar: Color,
    /// The mode line of a pane without the keyboard focus.
    idle_bar: Color,
    /// The background of the completion list.
    list: Color,
    divider: Color,
    edge: Option<Edge>,
    /// The light in the minibuffer while a question waits for an answer.
    glow: Option<Color>,
    error: Color,
    warning: Color,
    /// The icon of a folder.
    accent: Color,
    keyword: Color,
    kind: Color,
    function: Color,
    string: Color,
    constant: Color,
    comment: Color,
}

/// The 8 basic colors of a terminal, for the dark and for the light version. The 8 bright colors are
/// the same.
const HUES: [[Color; 2]; 8] = [
    [color!(0x5f_5d_66), color!(0x24_1f_31)],
    [color!(0xff_6b_5e), color!(0xc0_1c_28)],
    [color!(0x8f_f0_a4), color!(0x1c_70_33)],
    [color!(0xe5_a5_0a), color!(0x9c_6e_03)],
    [color!(0x99_c1_f1), color!(0x1a_5f_b4)],
    [color!(0xdc_8a_dd), color!(0x81_3d_9c)],
    [color!(0x7f_d1_cf), color!(0x0b_6e_75)],
    [color!(0xde_de_de), color!(0x5f_5d_66)],
];

impl From<&ThemeColors> for Grays {
    fn from(colors: &ThemeColors) -> Self {
        let color = |Rgb(red, green, blue)| Color::from_rgb8(red, green, blue);
        Self {
            window: color(colors.window),
            page: color(colors.page),
            text: color(colors.text),
            quiet: color(colors.quiet),
            line: color(colors.line),
            selection: color(colors.selection),
            found: color(colors.found),
            found_now: color(colors.found_now),
            bar: color(colors.bar),
            idle_bar: color(colors.idle_bar),
            list: color(colors.list),
            divider: color(colors.divider),
            edge: colors
                .edge
                .map(|ThemeEdge { lit, shaded }| Edge { lit: color(lit), shaded: color(shaded) }),
            glow: colors.glow.map(color),
            error: color(colors.error),
            warning: color(colors.warning),
            accent: color(colors.accent),
            keyword: color(colors.keyword),
            kind: color(colors.r#type),
            function: color(colors.function),
            string: color(colors.string),
            constant: color(colors.constant),
            comment: color(colors.comment),
        }
    }
}

/// Returns black or white, whichever is easier to read on a color.
fn ink(Rgb(red, green, blue): Rgb) -> Color {
    let color = Color::from_rgb8(red, green, blue);
    let has_white = color.relative_contrast(Color::WHITE) > color.relative_contrast(Color::BLACK);
    if has_white { Color::WHITE } else { Color::BLACK }
}

const fn meet(one: &Range<usize>, other: &Range<usize>) -> bool {
    one.start < other.end && other.start < one.end
}

impl From<ThemeSpace> for Space {
    fn from(space: ThemeSpace) -> Self {
        let ThemeSpace { gap, pad, corner, round, line, bar, shadow, edge } = space;
        let [gap, pad, corner, round, line, bar, shadow, edge] =
            [gap, pad, corner, round, line, bar, shadow, edge].map(f32::from);
        Self { gap, pad, corner, round, line, bar, mode: bar, shadow, edge }
    }
}

impl Grays {
    pub const fn is_light(&self) -> bool {
        self.page.r > 0.5
    }

    fn hue(&self, hue: Hue) -> Color {
        // The 6 levels of each channel in the color cube, which has the indexes 16 to 231.
        let step = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
        match hue {
            Hue::Text => self.text,
            Hue::Page => self.page,
            Hue::Rgb(red, green, blue) => Color::from_rgb8(red, green, blue),
            Hue::Index(index @ 0..16) => HUES[usize::from(index % 8)][usize::from(self.is_light())],
            Hue::Index(index @ 16..232) => {
                let index = index - 16;
                Color::from_rgb8(step(index / 36), step(index / 6 % 6), step(index % 6))
            }
            Hue::Index(index) => {
                let gray = 8 + 10 * (index - 232);
                Color::from_rgb8(gray, gray, gray)
            }
        }
    }

    const fn tone(&self, tone: Tone) -> Color {
        match tone {
            Tone::Plain | Tone::Folder | Tone::Head => self.text,
            Tone::Quiet => self.quiet,
            Tone::Pending => self.divider,
            Tone::New => self.string,
            Tone::Changed | Tone::Differs => self.kind,
            Tone::Danger => self.error,
        }
    }

    const fn code(&self, kind: Option<Kind>) -> Color {
        match kind {
            None => self.text,
            Some(Kind::Keyword | Kind::Tag) => self.keyword,
            Some(Kind::Type) => self.kind,
            Some(Kind::Function) => self.function,
            Some(Kind::Text) => self.string,
            Some(Kind::Constant) => self.constant,
            Some(Kind::Comment | Kind::Attribute) => self.comment,
        }
    }
}

/// The dark version without a theme. The grays of both versions are from libadwaita 1.10: the view, its text, dimmed
/// text, a hovered row, the sidebar and the borders. The selection is its blue accent color at 30%
/// opacity. A match of a search has the hue of its yellow accent color, and is as strong as the
/// contrast of 4.5:1 to comments allows. The match at the cursor has more saturation and an edge. The
/// highlighting colors are not from libadwaita.
pub const DARK: &Look = &Look { grays: DARK_GRAYS, other: None, space: PLAIN, mode_line: None };

pub const LIGHT: &Look = &Look { grays: LIGHT_GRAYS, other: None, space: PLAIN, mode_line: None };

/// The sizes without a theme, where the panes fill the window.
const PLAIN: Space = Space {
    gap: 0.0,
    pad: 0.0,
    corner: 0.0,
    round: 0.0,
    line: 20.0,
    bar: 24.0,
    mode: 24.0,
    shadow: 0.0,
    edge: 0.0,
};

const DARK_GRAYS: Grays = Grays {
    window: color!(0x1d_1d_20),
    page: color!(0x1d_1d_20),
    text: color!(0xff_ff_ff),
    quiet: color!(0x99_99_9b),
    line: color!(0x26_26_29),
    selection: color!(0x24_3c_5b),
    found: color!(0x3a_2f_1c),
    found_now: color!(0x43_2d_00),
    bar: color!(0x2e_2e32),
    idle_bar: color!(0x26_26_29),
    list: color!(0x26_26_29),
    divider: color!(0x3f_3f_41),
    edge: None,
    glow: None,
    error: color!(0xff_6b_5e),
    warning: color!(0xe5_a5_0a),
    accent: color!(0x81_d0_ff),
    keyword: color!(0xff_a3_48),
    kind: color!(0x99_c1_f1),
    function: color!(0x7f_d1_cf),
    string: color!(0x8f_f0_a4),
    constant: color!(0xdc_8a_dd),
    comment: color!(0x9a_99_96),
};

const LIGHT_GRAYS: Grays = Grays {
    window: color!(0xff_ff_ff),
    page: color!(0xff_ff_ff),
    text: color!(0x33_33_38),
    quiet: color!(0x6a_69_6e),
    line: color!(0xf7_f7_f7),
    selection: color!(0xc2_da_f7),
    found: color!(0xfb_eb_cb),
    found_now: color!(0xff_e9_b0),
    bar: color!(0xeb_eb_ed),
    idle_bar: color!(0xf7_f7_f7),
    list: color!(0xf7_f7_f7),
    divider: color!(0xd9_d9_da),
    edge: None,
    glow: None,
    error: color!(0xc0_1c_28),
    warning: color!(0x90_54_00),
    accent: color!(0x04_61_be),
    keyword: color!(0xa8_3c_00),
    kind: color!(0x1a_5f_b4),
    function: color!(0x0b_6e_75),
    string: color!(0x1c_70_33),
    constant: color!(0x81_3d_9c),
    comment: color!(0x6a_69_6e),
};

/// The user input that [`Page`] reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Click {
        row: usize,
        cell: usize,
        extend: bool,
    },
    /// A click on the button of a plugin in a row of the file.
    ClickButton(usize),
    /// The release of the left button, which ends a click or a selection.
    Release,
    /// A middle click, at a row and a cell of the file, or `None` in the terminal or a prompt.
    ClickMiddle(Option<(usize, usize)>),
    Wheel(isize),
    WheelInPane(isize),
    /// A turn of the wheel over another pane with a file.
    WheelIn(PaneId, isize),
    /// A click on a row of the completion list.
    ClickList(usize),
    /// A click on the mode line of the file.
    ClickMode,
    /// A click in another pane with a file, which gets the keyboard focus first.
    In(PaneId, Box<Self>),
    /// A movement of the border between the parts of a split. `second` is the new size of the second part
    /// in rows or cells, and `of` that of both.
    MoveBorder {
        split: usize,
        second: usize,
        of: usize,
    },
    /// A click in the pane with the terminal or a document, at a row and a cell, or `None` on its mode line.
    ClickPane(Option<(usize, usize)>),
    /// A click with Shift in the read-only document of the pane, or a movement of the mouse with
    /// the button pressed.
    SelectInPane {
        row: usize,
        cell: usize,
    },
    /// The number of rows, the widths of the file and of the window in cells, and the cells between two
    /// panes next to each other.
    Size {
        rows: usize,
        cells: usize,
        width: usize,
        seam: usize,
    },
}

impl Input {
    /// Returns the input for a pane with a file. `current` has the focus already.
    fn in_pane(self, pane: PaneId, current: PaneId) -> Self {
        if pane == current { self } else { Self::In(pane, Box::new(self)) }
    }

    /// Returns the input without its pane.
    fn inner(&self) -> &Self {
        if let Self::In(_, own) = self { own } else { self }
    }
}

/// A file in a pane.
#[derive(Clone, Copy, Debug)]
struct Sheet<'a> {
    pane: PaneId,
    rows: &'a [Row],
    is_listing: bool,
    /// The cells that the line numbers need beyond the usual ones.
    more_digits: usize,
    mode: &'a ModeLine,
    /// Whether the pane has the keyboard focus.
    is_active: bool,
}

impl Sheet<'_> {
    /// Returns the x position of the first cell of a row.
    fn start(&self, advance: f32) -> f32 {
        row_start(self.is_listing, self.more_digits, advance)
    }
}

/// Returns the x position of the first cell of a row. A listing does not have line numbers or fringes.
fn row_start(is_listing: bool, more_digits: usize, advance: f32) -> f32 {
    if is_listing { EDGE } else { gutter(advance) + float(more_digits) * advance }
}

/// A renderer for the text and the pictures of the window.
pub trait Draw: text::Renderer<Font = Font> + image::Renderer<Handle = Handle> {}

impl<Renderer> Draw for Renderer where
    Renderer: text::Renderer<Font = Font> + image::Renderer<Handle = Handle>
{
}

/// The only widget of the window. It draws a [`Screen`] and reports the user input.
#[derive(Debug)]
pub struct Page<'a> {
    screen: &'a Screen,
    look: &'a Look,
    /// The scale factor of the window.
    scale: f32,
    /// The state of the animations in a snapshot test.
    #[cfg(test)]
    moment: Option<Motion>,
}

impl<'a> Page<'a> {
    pub const fn new(screen: &'a Screen, look: &'a Look, scale: f32) -> Self {
        Self {
            screen,
            look,
            scale,
            #[cfg(test)]
            moment: None,
        }
    }

    /// Rounds a position to the nearest physical pixel. A glyph between two pixels must be
    /// rasterized again, which takes time.
    fn on_pixel(&self, place: f32) -> f32 {
        (place * self.scale).round() / self.scale
    }

    /// Returns the x position of the first cell of a row in the pane with the last keyboard focus.
    fn row_start(&self, advance: f32) -> f32 {
        row_start(self.screen.is_listing, self.screen.more_digits, advance)
    }

    /// Returns the file in a pane.
    fn sheet(&self, pane: PaneId) -> Option<Sheet<'a>> {
        let Screen { rows, is_listing, more_digits, mode, others, .. } = self.screen;
        if pane == self.screen.pane {
            let is_active = !self.is_in_tool();
            let (is_listing, more_digits) = (*is_listing, *more_digits);
            return Some(Sheet { pane, rows, is_listing, more_digits, mode, is_active });
        }
        let own = others.iter().find(|own| own.pane == pane)?;
        let FilePane { rows, is_listing, more_digits, mode, .. } = own;
        let (is_listing, more_digits) = (*is_listing, *more_digits);
        Some(Sheet { pane, rows, is_listing, more_digits, mode, is_active: false })
    }

    fn documentation(&self) -> Option<&'a DocumentationPane> {
        let leaving = match &self.screen.leaving {
            Some(Pane::Documentation(pane)) => Some(&**pane),
            _ => None,
        };
        self.screen.documentation.as_ref().or(leaving)
    }

    /// Whether the pane below the file shows a read-only document, and not the completions of a
    /// prompt.
    fn has_document(&self) -> bool {
        self.screen.documentation.as_ref().is_some_and(|pane| pane.chosen.is_none())
    }

    fn terminal(&self) -> Option<&'a TerminalPane> {
        let leaving = match &self.screen.leaving {
            Some(Pane::Terminal(pane)) => Some(pane),
            _ => None,
        };
        self.screen.terminal.as_ref().or(leaving)
    }

    /// Whether the terminal or the document in its pane has the keyboard focus.
    fn is_in_tool(&self) -> bool {
        let Screen { terminal, documentation, .. } = self.screen;
        let terminal = terminal.as_ref().map(|pane| pane.is_active);
        let documentation = documentation.as_ref().map(|pane| pane.mode.is_active);
        terminal.or(documentation).unwrap_or(false)
    }

    /// Returns the rows of the pane that closes.
    fn leaving_rows(&self) -> Option<usize> {
        let leaving = self.screen.leaving.as_ref()?;
        let rows = match leaving {
            Pane::Documentation(pane) => pane.height,
            Pane::Terminal(pane) => pane.height,
        };
        self.screen.layout.find(Slot::Tool).is_none().then_some(rows)
    }

    /// Returns the height of the pane that opens or closes below all others, with the gap above it. This
    /// is zero without such a pane.
    fn open_height(&self) -> f32 {
        let own = self.screen.layout.find(Slot::Tool);
        let own = own.filter(|_| self.screen.layout.has_tool_below()).map(|own| own.shown);
        let space = &self.look.space;
        let rows = own.or_else(|| self.leaving_rows());
        rows.map_or(0.0, |rows| space.gap + space.height(rows))
    }

    /// Returns the lower end of the text in the current pane during an animation. It moves with the pane
    /// below all others, between the last rows without and with that pane.
    fn text_end(&self, size: Size, advance: f32, progress: f32) -> f32 {
        let (screen, line) = (self.screen, self.look.space.line);
        let slot = Slot::File(screen.pane);
        let shown = screen.layout.find(slot).map_or(0, |own| own.shown);
        let height = |hidden| {
            let areas = self.areas(size, advance, hidden);
            areas.find(slot).map_or(0.0, |own| own.rows.height)
        };
        let open = self.open_height();
        let [with, without] = if height(0.0).total_cmp(&height(open)).is_eq() {
            [shown; 2]
        } else if screen.layout.has_tool_below() {
            [shown, whole(height(open) / line)]
        } else {
            [rest(shown, self.leaving_rows().unwrap_or_default()), shown]
        };
        let [with, without] = [with, without].map(float);
        self.on_pixel((without + (with - without) * progress) * line)
    }

    /// Returns the input for a turn of the mouse wheel over a pane, or `None` until the turns add up to a
    /// line.
    fn wheel(
        &self,
        state: &mut State,
        delta: mouse::ScrollDelta,
        slot: Option<Slot>,
    ) -> Option<Input> {
        state.wheel -= match delta {
            mouse::ScrollDelta::Lines { y, .. } => y * 3.0,
            // A touchpad reports physical pixels.
            mouse::ScrollDelta::Pixels { y, .. } => y / (self.look.space.line * self.scale),
        };
        let lines = isize::try_from(whole(state.wheel.abs())).unwrap_or(isize::MAX);
        if lines == 0 {
            return None;
        }
        let lines = if state.wheel < 0.0 { -lines } else { lines };
        state.wheel = state.wheel.fract();
        let Screen { documentation, terminal, .. } = self.screen;
        // The alternate screen cannot scroll, so there the wheel scrolls the file.
        let scrolls = |pane: &TerminalPane| pane.grid.scrollback != Scrollback::AlternateScreen;
        let has_scroll = documentation.is_some() || terminal.as_ref().is_some_and(scrolls);
        Some(match slot {
            Some(Slot::File(pane)) if pane != self.screen.pane => Input::WheelIn(pane, lines),
            Some(Slot::Tool) if has_scroll => Input::WheelInPane(lines),
            _ => Input::Wheel(lines),
        })
    }

    /// Returns the text at the right end of the minibuffer, truncated to half of its cells.
    fn note(&self, room: usize) -> String {
        cut(&self.screen.note, room / 2)
    }

    /// Returns the cells of the minibuffer that remain before its note.
    fn bottom_room(&self, room: usize) -> usize {
        const GAP: usize = 3;
        let has_note = !self.screen.note.is_empty();
        room.saturating_sub(if has_note { cells(&self.note(room)) + GAP } else { 0 })
    }

    /// Returns the content of the minibuffer in three parts, each with its first cell. The second
    /// part is the emphasized one, which stays visible when the line is truncated. The result is
    /// empty if no part is emphasized.
    fn emphasized(&self, room: usize) -> Vec<(usize, String)> {
        let Screen { bottom, bottom_strong: Range { start, end }, .. } = self.screen;
        let (Some(before), Some(strong)) = (bottom.get(..*start), bottom.get(*start..*end)) else {
            return Vec::new();
        };
        if strong.is_empty() {
            return Vec::new();
        }
        let room = self.bottom_room(room);
        let end = cells(before) + cells(strong);
        let (line, end) =
            if cells(bottom) <= room { (bottom.clone(), end) } else { around(bottom, end, room) };
        let (before, rest) = split_at_cell(&line, end.saturating_sub(cells(strong)));
        let (strong, after) = split_at_cell(rest, end - cells(before));
        let parts = [(0, before), (cells(before), strong), (end, after)];
        parts.map(|(cell, part)| (cell, part.to_owned())).to_vec()
    }

    /// Returns the content of the minibuffer before its note, truncated to `room` cells in total, and
    /// the cell of its cursor. The label of a prompt stays visible, unless almost no room remains for
    /// the input. A long question loses its middle, because it starts with the name of a file and ends
    /// with the answers.
    fn bottom(&self, room: usize) -> (String, usize) {
        const LEAST: usize = 8;
        let Screen { bottom, bottom_label, bottom_cursor, .. } = self.screen;
        let room = self.bottom_room(room);
        let Some(cursor) = *bottom_cursor else {
            let line = cut(bottom, room);
            let end = cells(&line);
            return (line, end);
        };
        let room = room.saturating_sub(1);
        match bottom.split_at_checked(*bottom_label) {
            Some((question, "")) => {
                let line = cut_middle(question, room);
                let end = cells(&line);
                (line, end)
            }
            Some((label, input)) if cells(label) + LEAST <= room => {
                let start = cells(label);
                let (input, cell) = around(input, cursor.saturating_sub(start), room - start);
                (format!("{label}{input}"), start + cell)
            }
            _ => around(bottom, cursor, room),
        }
    }

    /// Returns the area of the completion list without its scroll animation, relative to the rows
    /// of the file.
    fn list_area(&self, advance: f32) -> Option<Rectangle> {
        let ListPane { row, is_above, cell, width, entries, .. } = self.screen.list.as_ref()?;
        let (line, rim) = (self.look.space.line, self.look.space.rim());
        let (pad, height) = (PAD + rim, float(entries.len()) * line + 2.0 * rim);
        let x = self.row_start(advance) + float(*cell) * advance - pad;
        let y = float(*row) * line - if *is_above { 2.0 * rim } else { 0.0 };
        Some(Rectangle { x, y, width: float(*width) * advance + 2.0 * pad, height })
    }

    /// Returns the input for a press of the left button of the mouse, and remembers where it was.
    fn press(&self, state: &mut State, cursor: mouse::Cursor, bounds: Rectangle) -> Option<Input> {
        let at = cursor.position_in(bounds)?;
        let areas = self.areas(bounds.size(), state.advance, 0.0);
        let click = mouse::Click::new(at, mouse::Button::Left, state.click);
        state.click = Some(click);
        let input = self.click(state, at, &areas);
        if let Some(border) = areas.border(at) {
            state.border = Some(Hold { split: border.split, second: border.sizes[0], input });
            return None;
        }
        let input = input?;
        if let Input::ClickButton(_) = input.inner() {
            // The second click of a double click would stop the cell that the first one runs.
            if click.kind() != mouse::click::Kind::Single {
                return None;
            }
            state.is_held = true;
        }
        state.pressed = self.selects_in(&input);
        Some(input)
    }

    /// Returns the pane in which a movement of the mouse after this input selects text.
    fn selects_in(&self, input: &Input) -> Option<Slot> {
        match input {
            Input::In(pane, own) if matches!(**own, Input::Click { .. }) => Some(Slot::File(*pane)),
            Input::Click { .. } => Some(Slot::File(self.screen.pane)),
            Input::SelectInPane { .. } => Some(Slot::Tool),
            Input::ClickPane(Some(_)) if self.has_document() => Some(Slot::Tool),
            _ => None,
        }
    }

    /// Returns the pane and the row with the button under the mouse, unless something covers it.
    fn button_under(
        &self,
        state: &State,
        cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Option<(PaneId, usize)> {
        let at = cursor.position_in(bounds)?;
        let areas = self.areas(bounds.size(), state.advance, 0.0);
        if areas.border(at).is_some() {
            return None;
        }
        match self.click(state, at, &areas)? {
            Input::ClickButton(row) => Some((self.screen.pane, row)),
            Input::In(pane, own) => match *own {
                Input::ClickButton(row) => Some((pane, row)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Returns the input for a click with the left button. The mode line of the only pane and the
    /// minibuffer do not react.
    fn click(&self, state: &State, at: Point, areas: &Areas) -> Option<Input> {
        let line = self.look.space.line;
        let current = areas.find(Slot::File(self.screen.pane));
        if let Some((list, own)) = self.list_area(state.advance).zip(current) {
            let in_file = within(at, own.rows);
            if list.contains(in_file) {
                let row = whole((in_file.y - list.y - self.look.space.rim()) / line);
                return Some(Input::ClickList(row));
            }
        }
        let PaneArea { slot, rows, mode } = *areas.at(at)?;
        let in_rows = within(at, rows);
        match slot {
            Slot::File(pane) => {
                let sheet = self.sheet(pane)?;
                let input = if at.y > mode.y {
                    (areas.panes.len() > 1).then_some(Input::ClickMode)?
                } else if let Some(row) =
                    self.button_at(sheet, state.advance, in_rows).filter(|_| !state.shift)
                {
                    Input::ClickButton(row)
                } else {
                    let start = sheet.start(state.advance);
                    let (row, cell) = state.cell_at(in_rows, start, line);
                    Input::Click { row, cell, extend: state.shift }
                };
                Some(input.in_pane(pane, self.screen.pane))
            }
            Slot::Tool if at.y >= mode.y => Some(Input::ClickPane(None)),
            Slot::Tool if self.has_document() => {
                // In a document, the cursor goes to the nearest edge of a character.
                let (row, cell) = state.cell_at(in_rows, EDGE, line);
                Some(if state.shift {
                    Input::SelectInPane { row, cell }
                } else {
                    Input::ClickPane(Some((row, cell)))
                })
            }
            Slot::Tool => Some(Input::ClickPane(Some(state.pane_cell_at(in_rows, line)))),
        }
    }

    /// Returns the input for a movement of the mouse with the left button pressed. Outside of the pane
    /// where the button was pressed, the nearest row counts.
    fn drag(&self, state: &mut State, at: Point, areas: &Areas) -> Option<Input> {
        let space = &self.look.space;
        if let Some(Hold { split, second, input }) = &mut state.border {
            let border = areas.borders.iter().find(|border| border.split == *split)?;
            let new = border.second_at(at, space, state.advance);
            if new == *second {
                return None;
            }
            (*second, *input) = (new, None);
            return Some(Input::MoveBorder { split: *split, second: new, of: border.sizes[1] });
        }
        let PaneArea { slot, rows, .. } = *areas.find(state.pressed?)?;
        let last = whole(rows.height / space.line).saturating_sub(1);
        match slot {
            // A prompt can keep the focus away from the pane.
            Slot::File(pane) if pane != self.screen.pane => None,
            Slot::File(_) => {
                let start = self.row_start(state.advance);
                let (row, cell) = state.cell_at(within(at, rows), start, space.line);
                Some(Input::Click { row: row.min(last), cell, extend: true })
            }
            Slot::Tool => {
                let (row, cell) = state.cell_at(within(at, rows), EDGE, space.line);
                Some(Input::SelectInPane { row: row.min(last), cell })
            }
        }
    }

    /// Returns the input for a click with the middle button, which pastes the selection.
    fn click_middle(&self, state: &State, at: Point, areas: &Areas) -> Option<Input> {
        match areas.at(at) {
            Some(PaneArea { slot: Slot::File(pane), rows, mode }) if at.y <= mode.y => {
                let start = self.sheet(*pane)?.start(state.advance);
                let cell = state.cell_at(within(at, *rows), start, self.look.space.line);
                Some(Input::ClickMiddle(Some(cell)).in_pane(*pane, self.screen.pane))
            }
            Some(PaneArea { slot: Slot::Tool, .. }) => Some(Input::ClickMiddle(None)),
            _ => self.screen.bottom_cursor.map(|_| Input::ClickMiddle(None)),
        }
    }

    /// Returns the request for an input method, which opens its candidate window at the cursor.
    fn input_method(&self, state: &State, bounds: Rectangle) -> InputMethod {
        let (screen, advance) = (self.screen, state.advance);
        let space = &self.look.space;
        let areas = self.areas(bounds.size(), advance, 0.0);
        let bottom = areas.bottom;
        let rows = |slot| areas.find(slot).map_or(bottom, |own| own.rows);
        let terminal = screen.terminal.as_ref().filter(|pane| pane.is_active);
        let (area, x, y) = if screen.bottom_cursor.is_some() {
            let (_, cell) = self.bottom(text_cells(bottom.width, advance));
            let y = bottom.height - space.bar + space.inset();
            (bottom, EDGE + float(cell) * advance, y)
        } else if let Some((row, cell)) = terminal.and_then(|pane| pane.grid.cursor) {
            (rows(Slot::Tool), EDGE + f32::from(cell) * advance, f32::from(row) * space.line)
        } else {
            let row = screen.rows.iter().position(|row| row.is_current).unwrap_or_default();
            let cell = screen.rows.get(row).and_then(|row| row.cursors.first());
            let cell = cell.copied().unwrap_or_default();
            let start = self.row_start(advance);
            let area = rows(Slot::File(screen.pane));
            (area, start + float(cell) * advance, float(row) * space.line)
        };
        let (x, y) = (bounds.x + area.x + x, bounds.y + area.y + y);
        InputMethod::Enabled {
            cursor: Rectangle { x, y, width: 2.0, height: space.line },
            purpose: if terminal.is_some() { Purpose::Terminal } else { Purpose::Normal },
            preedit: state.preedit.clone(),
        }
    }
}

/// A border that the mouse holds.
#[derive(Debug)]
struct Hold {
    split: usize,
    /// The last size of the second part of the split.
    second: usize,
    /// The input for a click without a movement.
    input: Option<Input>,
}

#[derive(Default)]
struct State {
    advance: f32,
    /// The rows and the cells of the window, and the cells between two panes.
    size: (usize, usize, usize),
    /// The pane in which the user pressed the left button to select text. It is `None` while the button is
    /// not pressed.
    pressed: Option<Slot>,
    border: Option<Hold>,
    /// The last click with the left button.
    click: Option<mouse::Click>,
    /// The pane and the row with the button under the mouse.
    over: Option<(PaneId, usize)>,
    /// Whether the left button is pressed on this button.
    is_held: bool,
    shift: bool,
    wheel: f32,
    motion: Motion,
    /// The uncommitted text of an input method.
    preedit: Option<Preedit>,
    /// The pictures on the screen. The renderer loads a picture once for each handle.
    pictures: Vec<(Picture, Handle)>,
}

impl State {
    /// Returns the row and the cell of a point in an area with rows. The text starts at `start`, and
    /// `line` is the height of a row.
    fn cell_at(&self, at: Point, start: f32, line: f32) -> (usize, usize) {
        let cell = (at.x - start) / self.advance;
        (whole(at.y / line), whole(cell.round()))
    }

    /// Returns the row and the cell in the terminal.
    fn pane_cell_at(&self, at: Point, line: f32) -> (usize, usize) {
        (whole(at.y / line), whole((at.x - EDGE) / self.advance))
    }

    /// Makes a handle for each new picture on the screen, and drops those that are not on it.
    fn follow_pictures(&mut self, screen: &Screen) {
        let mut old = std::mem::take(&mut self.pictures);
        for picture in screen.pictures() {
            if self.pictures.iter().any(|(known, _)| known == picture) {
                continue;
            }
            let known = old.iter().position(|(known, _)| known == picture);
            let known = known.map(|index| old.swap_remove(index).1);
            let handle = known.unwrap_or_else(|| {
                let [width, height] = picture.size();
                Handle::from_rgba(width, height, picture.pixels().clone())
            });
            self.pictures.push((picture.clone(), handle));
        }
    }

    /// Updates `preedit` from an input method event, and returns the committed text.
    fn compose<'a>(&mut self, event: &'a input_method::Event) -> &'a str {
        self.preedit = match event {
            input_method::Event::Preedit(content, selection) => Some(Preedit {
                content: content.clone(),
                selection: selection.clone(),
                text_size: Some(Pixels(SIZE)),
            }),
            _ => None,
        };
        match event {
            input_method::Event::Commit(text) => text,
            _ => "",
        }
    }
}

/// Returns the position of a point relative to an area.
const fn within(at: Point, area: Rectangle) -> Point {
    Point::new(at.x - area.x, at.y - area.y)
}

/// Returns the height of a file in rows above an open pane with `pane` rows and a mode line.
fn rest(rows: usize, pane: usize) -> usize {
    rows.saturating_sub(pane + 2).max(1)
}

/// Returns the number of cells in an area without line numbers.
fn text_cells(width: f32, advance: f32) -> usize {
    whole((width - 2.0 * EDGE) / advance)
}

/// Returns the width of the left fringe, the line numbers and the gap before the text.
fn gutter(advance: f32) -> f32 {
    FRINGE + float(DIGITS + GAP) * advance
}

pub fn float(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "the cast saturates")]
const fn whole(value: f32) -> usize {
    value as usize
}

fn words(content: String, font: Font, line: f32) -> Text<String, Font> {
    Text {
        content,
        bounds: Size::new(f32::INFINITY, line),
        size: Pixels(SIZE),
        line_height: text::LineHeight::Absolute(Pixels(line)),
        font,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    }
}

impl<Renderer: Draw> Widget<Input, Theme, Renderer> for Page<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        if state.advance == 0.0 {
            let ruler = words("0".repeat(100), FONT, self.look.space.line);
            let ruler = Renderer::Paragraph::with_text(ruler.as_ref());
            state.advance = ruler.min_width() / 100.0;
        }
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Input>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let space = &self.look.space;
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let Rectangle { width, height, .. } = space.whole(bounds.size());
                let rows = whole(height / space.line).max(1);
                let cells = whole((width - gutter(state.advance) - FRINGE) / state.advance).max(1);
                let seam = space.seam(state.advance, self.scale);
                if state.size != (rows, cells, seam) {
                    state.size = (rows, cells, seam);
                    let width = text_cells(width, state.advance).max(1);
                    shell.publish(Input::Size { rows, cells, width, seam });
                }
                state.follow_pictures(self.screen);
                if state.motion.follow(self.screen, rows, *now) {
                    shell.request_redraw_at(*now + FRAME);
                }
                // Without a request, the input method is off, and the next key press arrives as a
                // key event.
                if !self.screen.wants_key {
                    shell.request_input_method(&self.input_method(state, bounds));
                }
            }
            Event::InputMethod(event) => {
                let text = state.compose(event).chars();
                for character in text.filter(|character| !character.is_control()) {
                    shell.publish(Input::Key(Key::character(character)));
                }
                shell.request_redraw();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) => {
                let text = text.as_deref();
                for key in keys(key, modified_key, *physical_key, *modifiers, text) {
                    shell.publish(Input::Key(key));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(input) = self.press(state, cursor, bounds) {
                    shell.publish(input);
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                let Some(at) = cursor.position_in(bounds) else { return };
                let areas = self.areas(bounds.size(), state.advance, 0.0);
                if let Some(input) = self.click_middle(state, at, &areas) {
                    shell.publish(input);
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let over = self.button_under(state, cursor, bounds);
                if state.over != over {
                    state.over = over;
                    shell.request_redraw();
                }
                let Some(at) = cursor.position_in(bounds) else { return };
                let areas = self.areas(bounds.size(), state.advance, 0.0);
                if let Some(input) = self.drag(state, at, &areas) {
                    shell.publish(input);
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if std::mem::take(&mut state.is_held) {
                    shell.request_redraw();
                }
                let mut pressed = state.pressed.take();
                if let Some(input) = state.border.take().and_then(|hold| hold.input) {
                    pressed = self.selects_in(&input);
                    shell.publish(input);
                }
                if pressed.is_some() {
                    shell.publish(Input::Release);
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let areas = self.areas(bounds.size(), state.advance, 0.0);
                let own = cursor.position_in(bounds).and_then(|at| areas.at(at));
                if let Some(input) = self.wheel(state, *delta, own.map(|own| own.slot)) {
                    shell.publish(input);
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let areas = self.areas(bounds.size(), state.advance, 0.0);
        let border = match &state.border {
            Some(hold) => areas.borders.iter().find(|border| border.split == hold.split),
            None => cursor.position_in(bounds).and_then(|at| areas.border(at)),
        };
        match border.map(|border| border.direction) {
            Some(Direction::Below) => mouse::Interaction::ResizingVertically,
            Some(Direction::Beside) => mouse::Interaction::ResizingHorizontally,
            None if self.button_under(state, cursor, bounds).is_some() => {
                mouse::Interaction::Pointer
            }
            None => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let State { advance, motion, pictures, .. } = state;
        #[cfg(test)]
        let motion = self.moment.as_ref().unwrap_or(motion);
        let bounds = layout.bounds();
        let open = self.open_height();
        let hidden = self.on_pixel(open * (1.0 - motion.pane()));
        let areas = self.areas(bounds.size(), *advance, hidden);
        let mut brush = Brush {
            renderer,
            window: bounds,
            area: areas.bottom,
            look: self.look,
            advance: *advance,
            pictures,
            alpha: 1.0,
            pulse: 0.0,
        };
        let touch = if state.is_held { Touch::Held } else { Touch::Over };
        let over = self.button_under(state, cursor, bounds).map(|over| (over, touch));
        for own in &areas.panes {
            let sheet = match own.slot {
                Slot::File(pane) => self.sheet(pane),
                Slot::Tool => None,
            };
            if let Some(sheet) = sheet {
                self.draw_file(&mut brush, sheet, own, &areas, motion, over);
            } else if hidden == 0.0 || hidden < open {
                self.draw_frame(&mut brush, own);
                self.draw_pane(&mut brush, own, areas.bottom.y);
                self.draw_well(&mut brush, own);
            }
        }
        self.draw_borders(&mut brush, &areas);
        if let Some(own) = areas.find(Slot::File(self.screen.pane)).filter(|_| !motion.moves_text())
        {
            // The frame of a list that ends in the last row is in front of the mode line.
            brush.area = own.rows;
            let shift = self.on_pixel(motion.text() * self.look.space.line);
            self.draw_list(&mut brush, motion.list(), shift, f32::INFINITY);
        }
        brush.area = areas.bottom;
        self.draw_bottom(&mut brush, motion);
    }
}

/// Draws rectangles and monospaced text at positions in an area. Each cell is `advance` wide.
struct Brush<'a, Renderer> {
    renderer: &'a mut Renderer,
    /// The bounds of the window.
    window: Rectangle,
    /// The current area, relative to the window.
    area: Rectangle,
    look: &'a Look,
    advance: f32,
    pictures: &'a [(Picture, Handle)],
    /// The opacity of everything that is drawn, from 0 to 1.
    alpha: f32,
    /// The opacity of the light on the current line.
    pulse: f32,
}

impl<Renderer: Draw> Brush<'_, Renderer> {
    /// Returns the bounds in the window of a rectangle in the current area.
    fn place(&self, x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        let (left, top) = (self.window.x + self.area.x, self.window.y + self.area.y);
        Rectangle { x: left + x, y: top + y, width, height }
    }

    fn fill(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color) {
        let bounds = self.place(x, y, width, height);
        self.renderer.fill_quad(Quad { bounds, ..Quad::default() }, color.scale_alpha(self.alpha));
    }

    /// Fills a rectangle with round corners.
    fn fill_round(&mut self, area: Rectangle, radius: impl Into<Radius>, color: Color) {
        let bounds = self.place(area.x, area.y, area.width, area.height);
        let quad = Quad { bounds, border: border::rounded(radius), ..Quad::default() };
        self.renderer.fill_quad(quad, color.scale_alpha(self.alpha));
    }

    /// Draws the beveled edge inside an area, if the theme has one.
    fn draw_edge(&mut self, area: Rectangle, is_raised: bool) {
        let Some(Edge { lit, shaded }) = self.look.grays.edge else { return };
        let (above, below) = if is_raised { (lit, shaded) } else { (shaded, lit) };
        let Rectangle { x, y, width, height } = area;
        // Each line of the edge is separate, so that the two colors meet in a diagonal.
        let mut inside = 0.0;
        while inside < self.look.space.edge {
            let (left, top) = (x + inside, y + inside);
            let (right, bottom) = (x + width - inside - 1.0, y + height - inside - 1.0);
            self.fill(left, top, right - left, 1.0, above);
            self.fill(left, top, 1.0, bottom - top, above);
            self.fill(left, bottom, right - left + 1.0, 1.0, below);
            self.fill(right, top, 1.0, bottom - top, below);
            inside += 1.0;
        }
    }

    /// Lights an area from its lower edge.
    fn glow(&mut self, area: Rectangle, corner: f32, color: Color) {
        let bounds = self.place(area.x, area.y, area.width, area.height);
        let quad =
            Quad { bounds, border: border::rounded(border::bottom(corner)), ..Quad::default() };
        let clear = Color { a: 0.0, ..color };
        let light = Linear::new(Radians::PI).add_stop(0.0, clear).add_stop(1.0, color);
        self.renderer.fill_quad(quad, light);
    }

    fn write(&mut self, content: &str, x: f32, y: f32, color: Color) {
        self.write_in(FONT, content, x, y, color);
    }

    /// Writes a string, cut off at the sides of the area.
    fn write_in(&mut self, font: Font, content: &str, x: f32, y: f32, color: Color) {
        let color = color.scale_alpha(self.alpha);
        let Rectangle { x: left, width, .. } = self.place(0.0, 0.0, self.area.width, 0.0);
        let area = Rectangle { x: left, width, ..self.window };
        for (cell, piece) in pieces(content) {
            let x = x + float(cell) * self.advance;
            let at = self.place(x, y, 0.0, 0.0).position();
            let mut words = words(piece.to_owned(), font, self.look.space.line);
            if is_emoji(piece) {
                (words.font, words.size) = (EMOJI, Pixels(EMOJI_SIZE));
            }
            self.renderer.fill_text(words, at, color, area);
        }
    }

    /// Writes a string in another size, in the middle of a height.
    fn write_small(
        &mut self,
        content: &str,
        is_bold: bool,
        size: f32,
        x: f32,
        height: f32,
        color: Color,
    ) {
        let color = color.scale_alpha(self.alpha);
        let Rectangle { x: left, width, .. } = self.place(0.0, 0.0, self.area.width, 0.0);
        let area = Rectangle { x: left, width, ..self.window };
        let advance = self.advance * size / SIZE;
        for (cell, piece) in pieces(content) {
            let at = self.place(x + float(cell) * advance, 0.0, 0.0, 0.0).position();
            let font = if is_bold { BOLD } else { FONT };
            let words = Text { size: Pixels(size), ..words(piece.to_owned(), font, height) };
            self.renderer.fill_text(words, at, color, area);
        }
    }

    /// Draws a picture as large as possible in an area at a position, clipped to a range of the
    /// height.
    fn draw_picture(&mut self, picture: &Picture, at: Point, area: [f32; 2], shown: Range<f32>) {
        let handle = self.pictures.iter().find(|(known, _)| known == picture);
        let Some((_, handle)) = handle else { return };
        let [width, height] = picture.size().map(|pixels| float(pixels as usize));
        let scale = (area[0] / width).min(area[1] / height);
        let bounds = self.place(at.x, at.y, width * scale, height * scale);
        let clip = self.place(0.0, shown.start, self.area.width, shown.end - shown.start);
        let image = Image::new(handle.clone()).opacity(self.alpha).snap(true);
        self.renderer.draw_image(image, bounds, clip);
    }

    /// Writes a string that ends at a distance from the right edge.
    fn write_right(&mut self, content: &str, edge: f32, y: f32, color: Color) {
        let width = float(content.chars().count()) * self.advance;
        self.write(content, self.area.width - edge - width, y, color);
    }
}

/// Returns the character of an icon in [`ICONS`].
const fn glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Folder => "\u{e000}",
        Icon::File => "\u{e001}",
        Icon::Code => "\u{e002}",
        Icon::Picture => "\u{e003}",
        Icon::Archive => "\u{e004}",
    }
}

/// Whether a piece of a string is an emoji that takes at least two cells. The font for text has the
/// narrow ones, such as the heart.
fn is_emoji(piece: &str) -> bool {
    let is_symbol = |first| matches!(first, '\u{2190}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}');
    let is_single = piece.graphemes(true).nth(1).is_none();
    let is_known = piece.contains('\u{fe0f}') || piece.chars().next().is_some_and(is_symbol);
    is_known && is_single && cells(piece) > 1
}

/// Splits a string into pieces, each with its first cell. A character that does not take exactly
/// one cell is a separate piece, because the glyphs of its fallback font are not as wide as the
/// cells.
fn pieces(text: &str) -> Vec<(usize, &str)> {
    if text.is_ascii() {
        return vec![(0, text)];
    }
    let mut pieces = Vec::new();
    let (mut cell, mut start, mut start_cell) = (0, 0, 0);
    for (at, letter) in text.grapheme_indices(true) {
        let width = cells(letter);
        if width != 1 {
            pieces.extend([(start_cell, &text[start..at]), (cell, letter)]);
            (start, start_cell) = (at + letter.len(), cell + width);
        }
        cell += width;
    }
    pieces.push((start_cell, &text[start..]));
    pieces.retain(|(_, piece)| !piece.is_empty());
    pieces
}

/// Width of the bar for a Git change, and height of the mark for deleted lines.
const GIT: f32 = 3.0;
/// Width of the mark for deleted lines.
const DELETED: f32 = 8.0;
/// The opacity of the light at the bottom of the minibuffer.
const GLOW: f32 = 0.22;
/// The opacity of the background of a version in a merge conflict. The comments keep a contrast of 4.5:1.
const VERSION: f32 = 0.4;
/// Padding on the left and the right of the completion list.
const PAD: f32 = 6.0;

impl Page<'_> {
    /// Draws a file with its mode line. `over` is the pane and the row with the button under the mouse.
    fn draw_file<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        sheet: Sheet<'_>,
        own: &PaneArea,
        areas: &Areas,
        motion: &Motion,
        over: Option<((PaneId, usize), Touch)>,
    ) where
        Renderer: Draw,
    {
        self.draw_frame(brush, own);
        brush.area = own.rows;
        if sheet.pane == self.screen.pane && motion.moves_text() {
            brush.pulse = motion.pulse();
            let shift = self.on_pixel(motion.text() * self.look.space.line);
            let end = self.text_end(brush.window.size(), brush.advance, motion.pane());
            self.draw_gliding_rows(brush, sheet, shift, end);
            self.draw_list(brush, motion.list(), shift, end);
        } else {
            brush.pulse = if sheet.pane == self.screen.pane { motion.pulse() } else { 0.0 };
            let over = over.filter(|((pane, _), _)| *pane == sheet.pane);
            // Only another pane can have more rows than it shows, for the slide of the pane below.
            let extent = self.screen.layout.find(own.slot);
            let extent = extent.filter(|_| sheet.pane != self.screen.pane && !motion.moves_text());
            let most = extent.map_or(usize::MAX, |extent| extent.shown);
            self.draw_rows(brush, sheet, most, over.map(|((_, row), touch)| (row, touch)));
        }
        brush.pulse = 0.0;
        self.draw_mode(brush, own.mode, (sheet.mode, ""), areas.bottom.y);
        self.draw_well(brush, own);
    }

    /// Draws the lines between panes next to each other. With a gap, the background separates them.
    fn draw_borders<Renderer: Draw>(&self, brush: &mut Brush<'_, Renderer>, areas: &Areas) {
        let is_beside = |border: &&PaneBorder| border.direction == Direction::Beside;
        for border in areas.borders.iter().filter(is_beside) {
            if self.look.space.gap == 0.0 {
                brush.area = border.area;
                let Rectangle { width, height, .. } = border.area;
                brush.fill(0.0, 0.0, width, height, self.look.grays.divider);
            }
        }
    }

    /// Draws at most this many rows of a file. `over` is the row with the button under the mouse.
    fn draw_rows<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        sheet: Sheet<'_>,
        most: usize,
        over: Option<(usize, Touch)>,
    ) where
        Renderer: Draw,
    {
        let line = self.look.space.line;
        let count = whole(brush.area.height / line).min(most).min(sheet.rows.len());
        let rows = &sheet.rows[..count];
        for (index, row) in rows.iter().enumerate() {
            let touch = over.filter(|(at, _)| *at == index).map_or(Touch::None, |(_, touch)| touch);
            self.draw_row(brush, sheet, row, float(index) * line, touch);
        }
        let start = sheet.start(brush.advance);
        self.draw_pictures(brush, &rows.iter(), start, 0.0, float(count) * line);
    }

    /// Draws the rows during an animation, with an offset from their final position. The rows are
    /// clipped at `end`.
    fn draw_gliding_rows<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        sheet: Sheet<'_>,
        shift: f32,
        end: f32,
    ) where
        Renderer: Draw,
    {
        let Screen { rows, above, below, .. } = self.screen;
        let line = self.look.space.line;
        let first = -float(above.len()) * line - shift;
        brush.renderer.start_layer(brush.place(0.0, 0.0, brush.area.width, end));
        for (index, row) in above.iter().chain(rows).chain(below).enumerate() {
            let y = first + float(index) * line;
            if y > -line && y < end {
                self.draw_row(brush, sheet, row, y, Touch::None);
            }
        }
        brush.renderer.end_layer();
        let rows = above.iter().chain(rows).chain(below);
        let start = sheet.start(brush.advance);
        self.draw_pictures(brush, &rows, start, first, end);
    }

    /// Draws the pictures of some rows, whose first one is at `top`. The rows can start or end in
    /// the middle of a picture. The pictures are also clipped at the start of the area and at `end`.
    fn draw_pictures<'r, Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        rows: &(impl Iterator<Item = &'r Row> + Clone),
        start: f32,
        top: f32,
        end: f32,
    ) {
        let most = rows.clone().map(|row| row.pictures.len()).max().unwrap_or_default();
        for place in 0..most {
            let pictures = rows.clone().map(|row| row.pictures.get(place));
            self.draw_column(brush, pictures, start, top, end);
        }
    }

    /// Draws the pictures at the same place in some rows.
    fn draw_column<'r, Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        rows: impl Iterator<Item = Option<&'r PictureRow>>,
        start: f32,
        top: f32,
        end: f32,
    ) {
        let line = self.look.space.line;
        let mut rows = rows.enumerate().peekable();
        while let Some((index, row)) = rows.next() {
            let Some(first) = row else { continue };
            let mut last = first;
            while let Some((_, next)) =
                rows.next_if(|(_, next)| next.is_some_and(|next| last.is_before(next)))
            {
                last = next.unwrap_or(last);
            }
            let y = top + float(index) * line;
            let shown = y.max(0.0)..(y + float(last.row + 1 - first.row) * line).min(end);
            if shown.is_empty() {
                continue;
            }
            let (x, y) = (start + float(first.cell) * brush.advance, y - float(first.row) * line);
            let area = [float(first.area[0]) * brush.advance, float(first.area[1]) * line];
            brush.draw_picture(&first.picture, Point::new(x, y), area, shown);
        }
    }

    fn draw_row<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        sheet: Sheet<'_>,
        row: &Row,
        y: f32,
        touch: Touch,
    ) where
        Renderer: Draw,
    {
        let start = sheet.start(brush.advance);
        if row.is_block {
            // A block has a gray background and no line number, because it is not part of the text.
            let x = start - EDGE;
            let width = brush.area.width - x;
            brush.fill(x, y, width, self.look.space.line, self.look.grays.line);
        }
        self.draw_text(brush, row, start, y, sheet.is_active);
        if let Some(button) = &row.button {
            let area = self.button_area(sheet, button, brush.advance, y);
            self.draw_button(brush, button, area, touch, row.is_dimmed);
        }
        if row.is_block {
            self.draw_fringe(brush, row.fringe, start, y);
        } else if !sheet.is_listing {
            // Only the first row of a wrapped line has a number.
            let number = match row.number {
                Number::Line => Some(row.line),
                Number::Other(number) => Some(number),
                Number::Hidden => None,
            };
            if let Some(number) = number.filter(|_| row.start == 0) {
                let digits = DIGITS + sheet.more_digits;
                let number = format!("{number:>digits$}");
                brush.write(&number, FRINGE, y, self.look.grays.quiet);
            }
            self.draw_fringe(brush, row.fringe, start, y);
        } else {
            self.draw_cuts(brush, row.fringe, [0.0, brush.area.width - brush.advance], y);
        }
    }

    /// Draws a row of the area for a picture that is still loading, in the color of the bars for a text.
    fn draw_gap<Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        gap: &Gap,
        start: f32,
        y: f32,
    ) {
        let line = self.look.space.line;
        let x = start + float(gap.cell) * brush.advance;
        let width = float(gap.width) * brush.advance;
        let color = self.look.grays.tone(Tone::Pending);
        // Only the ends of the area are round.
        let [above, below] =
            gap.ends.map(|is_end| if is_end { self.look.space.round } else { 0.0 });
        let radius = Radius::default().top(above).bottom(below);
        brush.fill_round(Rectangle { x, y, width, height: line }, radius, color);
    }

    /// Draws what is behind the text of a row and its selections: the light of the current line, the areas
    /// of pictures that are still loading, and the color of a version in a conflict.
    fn draw_ground<Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        row: &Row,
        start: f32,
        y: f32,
    ) {
        let line = self.look.space.line;
        if row.is_current {
            let area = Rectangle { x: 0.0, y, width: brush.area.width, height: line };
            brush.fill_round(area, self.look.space.round, self.look.grays.line);
            if brush.pulse > 0.0 {
                let light = self.look.grays.selection.scale_alpha(brush.pulse);
                brush.fill_round(area, self.look.space.round, light);
            }
        }
        for gap in &row.gaps {
            self.draw_gap(brush, gap, start, y);
        }
        if let Some(version) = row.version {
            // The colors of a match and of a selection, but weaker, so that both stand out here.
            let color = match version {
                Version::Upper => self.look.grays.found,
                Version::Lower => self.look.grays.selection,
            };
            let x = start - EDGE;
            brush.fill(x, y, brush.area.width - x, line, color.scale_alpha(VERSION));
        }
    }

    /// Draws a row of a file or of a read-only document, with its cursors and selections. The text
    /// starts at `start`.
    fn draw_text<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        row: &Row,
        start: f32,
        y: f32,
        is_active: bool,
    ) where
        Renderer: Draw,
    {
        let (grays, advance) = (&self.look.grays, brush.advance);
        let line = self.look.space.line;
        let has_keys = is_active && self.screen.bottom_cursor.is_none();
        let cursor_color = if has_keys { grays.text } else { grays.quiet };
        self.draw_ground(brush, row, start, y);
        let covered = || row.selected.iter().chain(row.found.iter().map(|found| &found.cells));
        let swatches: Vec<&Swatch> = row
            .swatches
            .iter()
            .filter(|swatch| !row.is_dimmed && !covered().any(|cells| meet(cells, &swatch.cells)))
            .collect();
        for swatch in &swatches {
            let x = start + float(swatch.cells.start) * advance;
            let width = float(swatch.cells.len()) * advance;
            self.draw_swatch(brush, Rectangle { x, y, width, height: line }, swatch.color);
        }
        for range in &row.selected {
            let x = start + float(range.start) * advance;
            brush.fill(x, y, float(range.len()) * advance, line, grays.selection);
        }
        for cells in row.brackets.iter().filter(|_| has_keys) {
            let x = start + float(cells.start) * advance;
            let area = Rectangle { x, y, width: float(cells.len()) * advance, height: line };
            brush.fill_round(area, self.look.space.round / 2.0, grays.divider);
        }
        for found in &row.found {
            let x = start + float(found.cells.start) * advance;
            let area = Rectangle { x, y, width: float(found.cells.len()) * advance, height: line };
            let radius = self.look.space.round / 2.0;
            if found.is_current {
                brush.fill_round(area, radius, grays.warning);
                brush.fill_round(area.shrink(1.0), (radius - 1.0).max(0.0), grays.found_now);
            } else {
                brush.fill_round(area, radius, grays.found);
            }
        }
        if let Some(RowIcon { cell, icon, is_ignored }) = row.icon {
            let is_accented = icon == Icon::Folder && !is_ignored;
            let color = if is_accented && !row.is_dimmed { grays.accent } else { grays.quiet };
            // The lines of an icon are sharp only at a whole pixel.
            let x = (start + float(cell) * advance).round();
            brush.write_in(ICONS, glyph(icon), x, y, color);
        }
        let is_struck = |cell| row.struck.iter().any(|cells| cells.contains(&cell));
        for piece in &row.pieces {
            let x = start + float(piece.cell) * advance;
            if piece.tone == Tone::Pending {
                let width = float(cells(&piece.text)) * advance;
                let area = Rectangle { x, y: y + 0.3 * line, width, height: 0.4 * line };
                brush.fill_round(area, self.look.space.round / 2.0, grays.tone(piece.tone));
                continue;
            }
            let is_bold = matches!(piece.tone, Tone::Folder | Tone::Head | Tone::Differs);
            let font = if is_bold { BOLD } else { FONT };
            let swatch = swatches.iter().find(|swatch| swatch.cells.contains(&piece.cell));
            let color = match piece.tone {
                _ if is_struck(piece.cell) => grays.error,
                _ if let Some(swatch) = swatch => ink(swatch.color),
                _ if row.is_dimmed => grays.quiet,
                tone => grays.tone(tone),
            };
            brush.write_in(font, &piece.text, x, y, color);
        }
        for part in &row.parts {
            let x = start + float(part.cell) * advance;
            let swatch = swatches.iter().find(|swatch| swatch.cells.contains(&part.cell));
            let color = match swatch {
                _ if is_struck(part.cell) => grays.error,
                Some(swatch) => ink(swatch.color),
                None if row.is_dimmed => grays.quiet,
                None => grays.code(part.kind),
            };
            brush.write(&part.text, x, y, color);
        }
        self.draw_replaced(brush, row, start, y);
        for label in &row.labels {
            let x = start + float(label.cell) * advance;
            let width = float(cells(&label.text)) * advance;
            let area = Rectangle { x, y, width, height: line };
            brush.fill_round(area, self.look.space.round / 2.0, grays.warning);
            brush.write_in(BOLD, &label.text, x, y, grays.page);
        }
        for mark in row.faults.iter().filter(|_| !row.is_dimmed) {
            let color = if mark.is_error { grays.error } else { grays.warning };
            let x = start + float(mark.cells.start) * advance;
            brush.fill(x, y + line - 2.0, float(mark.cells.len()) * advance, 2.0, color);
        }
        for cells in &row.links {
            let x = start + float(cells.start) * advance;
            brush.fill(x, y + line - 2.0, float(cells.len()) * advance, 1.0, grays.quiet);
        }
        let pieces = row.pieces.iter().map(|piece| (piece.cell, piece.text.as_str()));
        let parts = row.parts.iter().map(|part| (part.cell, part.text.as_str()));
        let texts: Vec<_> = pieces.chain(parts).collect();
        let shape = if has_keys { self.screen.cursor } else { Cursor::Bar };
        for cell in &row.cursors {
            self.draw_cursor(brush, &texts, (start, *cell, y), shape, cursor_color);
        }
    }

    /// Draws the new texts of a replacement, and the lines through the old ones.
    fn draw_replaced<Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        row: &Row,
        start: f32,
        y: f32,
    ) {
        let (grays, advance) = (&self.look.grays, brush.advance);
        for part in &row.added {
            brush.write(&part.text, start + float(part.cell) * advance, y, grays.string);
        }
        let middle = y + (self.look.space.line / 2.0).round();
        for cells in &row.struck {
            let x = start + float(cells.start) * advance;
            brush.fill(x, middle, float(cells.len()) * advance, 1.0, grays.error);
        }
    }

    /// Draws the background of a color value. A color that is hard to see on the page has an edge.
    fn draw_swatch<Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        area: Rectangle,
        Rgb(red, green, blue): Rgb,
    ) {
        let (grays, radius) = (&self.look.grays, self.look.space.round / 2.0);
        let color = Color::from_rgb8(red, green, blue);
        if color.relative_contrast(grays.page) < 1.2 {
            brush.fill_round(area, radius, grays.divider);
            brush.fill_round(area.shrink(1.0), (radius - 1.0).max(0.0), color);
        } else {
            brush.fill_round(area, radius, color);
        }
    }

    /// Draws a cursor at a cell of a line that starts at `start`. A block has the character of the
    /// line in the color of the page.
    fn draw_cursor<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        texts: &[(usize, &str)],
        (start, cell, y): (f32, usize, f32),
        shape: Cursor,
        color: Color,
    ) where
        Renderer: Draw,
    {
        let (line, advance) = (self.look.space.line, brush.advance);
        let mut texts = texts.iter();
        let text = texts.find(|(first, text)| (*first..first + cells(text)).contains(&cell));
        let under = text.and_then(|(first, text)| {
            let mut end = *first;
            text.graphemes(true).find(|own| {
                end += cells(own);
                end > cell
            })
        });
        let under = under.unwrap_or(" ");
        let (x, width) = (start + float(cell) * advance, float(cells(under).max(1)) * advance);
        match shape {
            Cursor::Bar => brush.fill(bar_at(start, cell, advance), y, 2.0, line, color),
            Cursor::Underline => brush.fill(x, y + line - 2.0, width, 2.0, color),
            Cursor::Block => {
                brush.fill(x, y, width, line, color);
                brush.write(under, x, y, self.look.grays.page);
            }
        }
    }

    /// Draws the marks of a line that continues on the left or the right, at these x positions.
    fn draw_cuts<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        fringe: Fringe,
        places: [f32; 2],
        y: f32,
    ) where
        Renderer: Draw,
    {
        let marks = ["\u{2039}", "\u{203a}"].into_iter().zip(places).zip(fringe.is_cut);
        for ((mark, x), _) in marks.filter(|(_, is_cut)| *is_cut) {
            brush.write(mark, x, y, self.look.grays.quiet);
        }
    }

    /// Draws the mark of an error or a warning on the left, the Git changes on the right, and the
    /// marks of a cut line next to the text.
    fn draw_fringe<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        fringe: Fringe,
        start: f32,
        y: f32,
    ) where
        Renderer: Draw,
    {
        let Look { grays, space, .. } = self.look;
        let (width, advance) = (brush.area.width, brush.advance);
        if let Some(is_error) = fringe.has_error {
            let color = if is_error { grays.error } else { grays.warning };
            brush.write_in(BOLD, "!", (FRINGE - advance) / 2.0, y, color);
        }
        self.draw_cuts(brush, fringe, [start - advance, width - FRINGE], y);
        if let Some(novelty) = fringe.novelty {
            let color = match novelty {
                Novelty::New => grays.string,
                Novelty::Changed => grays.kind,
            };
            brush.fill(width - GIT, y, GIT, space.line, color);
        }
        if fringe.is_after_deleted {
            brush.fill(width - DELETED, y, DELETED, GIT, grays.error);
        }
        if fringe.is_before_deleted {
            brush.fill(width - DELETED, y + space.line - GIT, DELETED, GIT, grays.error);
        }
    }

    /// Draws the completion list at the cursor, over the text. The list is clipped at `end`.
    fn draw_list<Renderer>(&self, brush: &mut Brush<'_, Renderer>, alpha: f32, shift: f32, end: f32)
    where
        Renderer: Draw,
    {
        let (grays, advance) = (&self.look.grays, brush.advance);
        let line = self.look.space.line;
        let area = self.list_area(advance);
        let Some((ListPane { entries, chosen, .. }, area)) = self.screen.list.as_ref().zip(area)
        else {
            return;
        };
        let Rectangle { x, y, width, height } = Rectangle { y: area.y - shift, ..area };
        let bounds = brush.place(x, y, width, height);
        let Space { round, shadow, .. } = self.look.space;
        let window = Rectangle { height: brush.place(0.0, end, 0.0, 0.0).y, ..brush.window };
        let Some(area) = bounds.expand(2.0 * shadow).intersection(&window) else { return };
        brush.renderer.start_layer(area);
        brush.alpha = alpha;
        let rim = self.look.space.rim();
        if grays.edge.is_some() {
            brush.fill(x, y, width, height, grays.list);
            brush.draw_edge(Rectangle { x, y, width, height }, true);
        } else if brush.alpha < 1.0 || round > 0.0 {
            // One rectangle with a border, because a separate rectangle for the border would be
            // visible through the transparent list.
            let color = if round > 0.0 { grays.divider } else { grays.quiet };
            let color = color.scale_alpha(brush.alpha);
            let border = Border { color, width: 1.0, radius: (round + rim).into() };
            let alpha = brush.alpha * if grays.is_light() { 0.14 } else { 0.4 };
            let shadow = Shadow {
                color: if shadow > 0.0 {
                    Color::BLACK.scale_alpha(alpha)
                } else {
                    Color::TRANSPARENT
                },
                offset: Vector::new(0.0, shadow / 6.0),
                blur_radius: shadow,
            };
            let frame = Quad { bounds, border, shadow, ..Quad::default() };
            brush.renderer.fill_quad(frame, grays.list.scale_alpha(brush.alpha));
        } else {
            brush.fill(x, y, width, height, grays.quiet);
            brush.fill(x + 1.0, y + 1.0, width - 2.0, height - 2.0, grays.list);
        }
        for (index, (label, detail)) in entries.iter().enumerate() {
            let y = y + rim + float(index) * line;
            let is_chosen = index == *chosen;
            if is_chosen {
                // Without a rim, the row leaves out the lines of the frame.
                let edge = rim.max(1.0);
                let (top, width) = (if rim > 0.0 { 0.0 } else { 1.0 }, width - 2.0 * edge);
                let area = Rectangle { x: x + edge, y: y + top, width, height: line - 2.0 * top };
                brush.fill_round(area, round, grays.selection);
            }
            brush.write(label, x + rim + PAD, y, grays.text);
            let detail_width = float(cells(detail)) * advance;
            let color = if is_chosen { grays.text } else { grays.quiet };
            brush.write(detail, x + width - rim - PAD - detail_width, y, color);
        }
        brush.alpha = 1.0;
        brush.renderer.end_layer();
    }

    /// Draws the background of a pane from its top to its mode line. Without a theme, the panes
    /// have the background of the window.
    fn draw_frame<Renderer>(&self, brush: &mut Brush<'_, Renderer>, own: &PaneArea)
    where
        Renderer: Draw,
    {
        let Look { grays, space, .. } = self.look;
        if grays.page == grays.window {
            return;
        }
        brush.area = own.card();
        let area = Rectangle { x: 0.0, y: 0.0, ..brush.area };
        brush.fill_round(area, space.corner, grays.page);
    }

    /// Draws the sunken edge around the text of a pane, in front of its last row.
    fn draw_well<Renderer>(&self, brush: &mut Brush<'_, Renderer>, own: &PaneArea)
    where
        Renderer: Draw,
    {
        let (mode, y) = (own.mode, own.card().y);
        // A mode line with space around it is inside the edge.
        let is_inside = self.look.mode_line.as_ref().is_some_and(|file| file.bar.inset);
        let end = if is_inside { mode.y + mode.height } else { mode.y };
        brush.area = Rectangle { y, height: end - y, ..mode };
        brush.draw_edge(Rectangle { x: 0.0, y: 0.0, ..brush.area }, false);
    }

    /// Draws a mode line in its area, dimmed if its pane is not active. The minibuffer starts at
    /// `end`. A divider separates the mode line from the minibuffer or from a pane without a gap.
    fn draw_mode<Renderer>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        area: Rectangle,
        (mode, keys): (&ModeLine, &str),
        end: f32,
    ) where
        Renderer: Draw,
    {
        let Look { grays, space, .. } = self.look;
        let bar = if mode.is_active { grays.bar } else { grays.idle_bar };
        let ink = self.look.on_bar(bar);
        let text = if mode.is_active { ink.text } else { ink.quiet };
        brush.area = area;
        let Rectangle { width, height, .. } = area;
        // The corners become round while an opening pane moves the mode line up.
        let below = (end - area.y - height).max(0.0);
        let corners = border::bottom(space.corner.min(below));
        if let Some(file) = &self.look.mode_line {
            brush.draw_mode_line(file, (mode, keys), corners, space.gap == 0.0 || below == 0.0);
            return;
        }
        brush.fill_round(Rectangle { x: 0.0, y: 0.0, ..area }, corners, bar);
        if space.gap == 0.0 || below == 0.0 {
            brush.fill(0.0, height - 1.0, width, 1.0, grays.divider);
        }
        brush.draw_edge(Rectangle { x: 0.0, y: 0.0, ..area }, true);
        let room = text_cells(width - 2.0 * space.pad, brush.advance);
        let mut x = space.pad + EDGE;
        for Field { field, text: part, server } in mode_line::fitting(mode, room) {
            let font = if field == ModeField::Name { BOLD } else { FONT };
            let color = match field {
                ModeField::Errors => ink.error,
                ModeField::Servers if server.is_some_and(|server| server.is_off) => ink.warning,
                _ => text,
            };
            brush.write_in(font, &part, x, space.inset(), color);
            x += float(cells(&part) + mode_line::GAP) * brush.advance;
        }
    }

    /// Draws the terminal or the documentation with its mode line. While the pane opens or closes,
    /// its lower part is below the edge of the window. The minibuffer starts at `end`.
    fn draw_pane<Renderer>(&self, brush: &mut Brush<'_, Renderer>, own: &PaneArea, end: f32)
    where
        Renderer: Draw,
    {
        let (grays, advance) = (&self.look.grays, brush.advance);
        let (line, inset) = (self.look.space.line, self.look.space.inset());
        brush.area = own.rows;
        if let Some(pane @ DocumentationPane { rows, mode, .. }) = self.documentation() {
            if let Some(chosen) = pane.chosen {
                let y = float(chosen) * line;
                let area = Rectangle { x: 0.0, y, width: brush.area.width, height: line };
                brush.fill_round(area, self.look.space.round, grays.selection);
            }
            let ends = [0.0, brush.area.width - advance];
            for (index, row) in rows.iter().enumerate() {
                let y = float(index) * line;
                self.draw_text(brush, row, EDGE, y, mode.is_active);
                self.draw_cuts(brush, row.fringe, ends, y);
            }
            self.draw_pictures(brush, &rows.iter(), EDGE, 0.0, float(pane.height) * line);
            let details = EDGE + float(pane.detail_cell) * advance;
            for (row, detail) in pane.details.iter().enumerate() {
                let color = if pane.chosen == Some(row) { grays.text } else { grays.quiet };
                brush.write(detail, details, float(row) * line, color);
            }
            for (row, DiffLine { kind, text }) in (pane.diff_row..).zip(&pane.diff) {
                let (sign, color) = match kind {
                    DiffKind::Note => ("", grays.quiet),
                    DiffKind::Old => ("- ", grays.error),
                    DiffKind::New => ("+ ", grays.string),
                };
                let y = float(row) * line;
                brush.write(sign, EDGE, y, color);
                brush.write(text, EDGE + float(cells(sign)) * advance, y, color);
            }
            self.draw_mode(brush, own.mode, (mode, pane.key_help), end);
            let pad = self.look.space.pad;
            let room = text_cells(brush.area.width - 2.0 * pad, advance);
            let has_room = cells(&mode.to_string()) + 2 + cells(pane.key_help) <= room;
            if mode.is_active && has_room && self.look.mode_line.is_none() {
                let ink = self.look.on_bar(grays.bar);
                brush.write_right(pane.key_help, pad + EDGE, inset, ink.quiet);
            }
        } else if let Some(pane @ TerminalPane { grid, links, height, is_active }) = self.terminal()
        {
            for (row, runs) in grid.rows.iter().take(*height).enumerate() {
                let y = float(row) * line;
                for run in runs {
                    let x = EDGE + f32::from(run.cell) * advance;
                    if run.back != Hue::Page {
                        let width = f32::from(run.width) * advance;
                        brush.fill(x, y, width, line, grays.hue(run.back));
                    }
                    let font = if run.is_bold { BOLD } else { FONT };
                    brush.write_in(font, &run.text, x, y, grays.hue(run.fore));
                }
            }
            for link in links.iter().filter(|link| link.row < *height) {
                let (x, y) = (EDGE + float(link.cells.start) * advance, float(link.row + 1) * line);
                let width = float(link.cells.len()) * advance;
                brush.fill(x, y - 2.0, width, 1.0, grays.quiet);
            }
            if let Some((row, cell)) = grid.cursor.filter(|(row, _)| usize::from(*row) < *height) {
                let (x, y) = (bar_at(EDGE, cell.into(), advance), f32::from(row) * line);
                let has_keys = *is_active && self.screen.bottom_cursor.is_none();
                let color = if has_keys { grays.text } else { grays.quiet };
                brush.fill(x, y, 2.0, line, color);
            }
            self.draw_mode(brush, own.mode, (&pane.mode(), ""), end);
        }
    }

    /// Draws the list of the next keys and the minibuffer as the last rows of the lowest pane.
    /// `hint_alpha` is the opacity of the hint, which can fade in.
    fn draw_bottom<Renderer>(&self, brush: &mut Brush<'_, Renderer>, motion: &Motion)
    where
        Renderer: Draw,
    {
        let (screen, Look { grays, space, .. }) = (self.screen, self.look);
        let (advance, line_height) = (brush.advance, space.line);
        // An opening or closing pane extends behind the minibuffer, so the minibuffer needs its own
        // layer.
        let Rectangle { x, width, height, .. } = brush.area;
        let y = height - space.bar + space.inset();
        let whole =
            Rectangle { x: -x, y: 0.0, width: brush.window.width, height: height + space.gap };
        brush.renderer.start_layer(brush.place(whole.x, whole.y, whole.width, whole.height));
        brush.fill(whole.x, whole.y, whole.width, whole.height, grays.window);
        let page = Rectangle { x: -space.pad, y: 0.0, width: width + 2.0 * space.pad, height };
        brush.fill_round(page, border::bottom(space.corner), grays.page);
        if let Some(glow) = grays.glow.filter(|_| screen.has_question) {
            brush.glow(page, space.corner, glow.scale_alpha(GLOW * motion.glow()));
        }
        brush.draw_edge(page, false);
        for (index, row) in screen.guide.iter().enumerate() {
            self.draw_text(brush, row, EDGE, float(index) * line_height, false);
        }
        let room = text_cells(width, advance);
        let (line, cursor) = self.bottom(room);
        let parts = self.emphasized(room);
        if parts.is_empty() {
            brush.write(&line, EDGE, y, grays.text);
        }
        for ((cell, part), font) in parts.iter().zip([FONT, BOLD, FONT]) {
            brush.write_in(font, part, EDGE + float(*cell) * advance, y, grays.text);
        }
        let cell = cells(&line);
        if screen.bottom_cursor.is_some() {
            self.draw_cursor(brush, &[(0, &line)], (EDGE, cursor, y), screen.cursor, grays.text);
        }
        brush.write_right(&self.note(room), EDGE, y, grays.quiet);
        brush.alpha = motion.list();
        let left = self.bottom_room(room).saturating_sub(cell);
        for (at, part) in screen.hint.iter().flat_map(|hint| in_line(hint, left)) {
            brush.write(&part, EDGE + float(cell + at) * advance, y, grays.quiet);
        }
        brush.alpha = 1.0;
        brush.renderer.end_layer();
    }
}

/// Returns the left edge of the cursor bar before a cell. The bar covers the last pixel of the cell
/// before it and the first pixel of its own, so that both letters stay legible.
fn bar_at(start: f32, cell: usize, advance: f32) -> f32 {
    start + float(cell) * advance - 1.0
}

/// Returns the part of a line around its cursor that fits into `room` cells, and the cell of the
/// cursor in it.
fn around(line: &str, cursor: usize, room: usize) -> (String, usize) {
    let end = cells(line);
    let start = cut(line, (cursor + room / 2).max(room).min(end));
    let shown = cut_start(&start, room);
    let cell = cursor.saturating_sub(cells(&start).saturating_sub(cells(&shown)));
    (shown, cell)
}

/// Splits a string before the character that contains or follows a cell.
fn split_at_cell(line: &str, cell: usize) -> (&str, &str) {
    let mut end = 0;
    let start = line.grapheme_indices(true).find(|(_, letter)| {
        end += cells(letter);
        end > cell
    });
    line.split_at(start.map_or(line.len(), |(byte, _)| byte))
}

/// Truncates the middle of a string that is wider than `room`, with a third of the room for its
/// start.
fn cut_middle(text: &str, room: usize) -> String {
    let start = cut(text, room / 3);
    if cells(text) <= room || start.is_empty() {
        return cut_start(text, room);
    }
    let end = cut_start(text, room - cells(&start) + 1);
    format!("{start}{}", end.strip_prefix('\u{2026}').unwrap_or(&end))
}

/// Returns the parts of a hint with their first cells, truncated to `room` cells in total.
fn in_line(hint: &Hint, room: usize) -> Vec<(usize, String)> {
    const GAP: usize = 3;
    if hint.count == 0 {
        let reason = cut(&hint.about, room.saturating_sub(GAP));
        let none = if reason.is_empty() { "No match".to_owned() } else { reason };
        let start = room.checked_sub(cells(&none)).filter(|start| *start >= GAP);
        return start.map(|start| (start, none)).into_iter().collect();
    }
    let rest = cut(&hint.rest, room);
    let about_start = cells(&rest) + GAP;
    let mut left = room.saturating_sub(about_start);
    let place = format!("{} of {}", hint.place, hint.count);
    let whole = format!("{place}, TAB shows all");
    let has_room = cells(&hint.about) + GAP + cells(&whole) <= left;
    let end = if has_room && !hint.has_pane { whole } else { place };
    let mut parts = vec![(0, rest)];
    if hint.count > 1 && cells(&end) <= left {
        left = left.saturating_sub(cells(&end) + GAP);
        parts.push((room - cells(&end), end));
    }
    // The end of a path is more useful than its start.
    let shorten = if hint.is_path { cut_start } else { cut };
    if left > 1 {
        parts.push((about_start, shorten(&hint.about, left)));
    }
    parts.retain(|(_, part)| !part.is_empty());
    parts
}

impl<'a, Renderer> From<Page<'a>> for Element<'a, Input, Theme, Renderer>
where
    Renderer: Draw + 'a,
{
    fn from(page: Page<'a>) -> Self {
        Self::new(page)
    }
}

#[cfg(test)]
pub mod tests {
    use std::time::{Duration, Instant};

    use iced::Settings;
    use iced::advanced::renderer::Headless as _;
    use iced::keyboard::key::Named;
    use iced::theme::Palette;
    use iced_test::Simulator;
    use iced_test::runtime::user_interface::{self, Cache, UserInterface};
    use text_editor_interface::ButtonIcon;
    use text_editor_window::{
        Extent, FilePane, FileState, Found, Grid, Label, Layout as PaneLayout, Link, Mark, Moves,
        Part, Piece, RowButton, Run, ServerMark, ThemeFile,
    };

    use super::*;
    use crate::motion::tests::between;

    const LINE: f32 = PLAIN.line;
    const BAR: f32 = PLAIN.bar;

    /// The dark and the light version of a theme file.
    fn versions(text: &str) -> [Look; 2] {
        let file = ThemeFile::read(text).unwrap();
        let theme = WindowTheme { id: "theme".into(), name: "Theme".into(), file };
        [Mode::Dark, Mode::Light].map(|mode| Look::new(Some(&theme), None, mode))
    }

    fn adwaita() -> [Look; 2] {
        versions(include_str!("../../../plugins/themes/adwaita/theme.toml"))
    }

    fn bevel() -> [Look; 2] {
        versions(include_str!("../../../plugins/themes/bevel/theme.toml"))
    }

    fn modus() -> [Look; 2] {
        versions(include_str!("../../../plugins/themes/modus/theme.toml"))
    }

    /// Both versions of each theme in this repository.
    fn themes() -> impl Iterator<Item = Look> {
        adwaita().into_iter().chain(bevel()).chain(modus())
    }

    /// Both versions of the look without a theme, and of each theme.
    fn looks() -> impl Iterator<Item = Look> {
        [DARK.clone(), LIGHT.clone()].into_iter().chain(themes())
    }

    fn hint() -> Hint {
        let about = "C-x C-s   Writes the file to the disk.".into();
        Hint { rest: "ve".into(), about, place: 1, count: 14, ..Hint::default() }
    }

    fn line(hint: &Hint, room: usize) -> String {
        let mut line = String::new();
        let mut parts = in_line(hint, room);
        parts.sort_by_key(|(at, _)| *at);
        for (at, part) in parts {
            assert!(cells(&line) <= at, "{room}");
            line = format!("{line:at$}{part}");
        }
        line
    }

    #[test]
    fn a_hint_fills_one_line_and_no_more() {
        let hint = hint();
        let about = "ve   C-x C-s   Writes the file to the disk.";
        assert_eq!(line(&hint, 70), format!("{about:47} 1 of 14, TAB shows all"));
        assert_eq!(line(&hint, 60), format!("{about:52} 1 of 14"));
        assert_eq!(line(&hint, 24), "ve   C-x C-s \u{2026}   1 of 14");
        assert_eq!(line(&hint, 12), "ve   1 of 14");
        assert_eq!(line(&hint, 2), "ve");
        assert_eq!(line(&hint, 1), "\u{2026}");
        let with_pane = Hint { has_pane: true, ..hint.clone() };
        assert_eq!(line(&with_pane, 70), format!("{about:62} 1 of 14"));
        assert_eq!(line(&Hint { count: 1, ..hint.clone() }, 70), about);
        for room in 0..80 {
            assert!(cells(&line(&hint, room)) <= room, "{room}");
        }
    }

    #[test]
    fn a_hint_without_a_match_is_at_the_right() {
        let hint = Hint::default();
        assert_eq!(line(&hint, 20), "            No match");
        assert_eq!(line(&hint, 11), "   No match");
        assert_eq!(line(&hint, 10), "");
        let hint = Hint { about: "No server".into(), ..hint };
        assert_eq!(line(&hint, 14), "     No server");
        assert_eq!(line(&hint, 11), "   No serv\u{2026}");
    }

    #[test]
    fn a_long_input_keeps_the_label_of_its_prompt() {
        let bottom = |label: &str, input: &str, room| {
            let bottom = format!("{label}{input}");
            let bottom_cursor = Some(cells(&bottom));
            let screen = Screen { bottom, bottom_label: label.len(), bottom_cursor, ..screen() };
            let (line, cursor) = Page::new(&screen, DARK, 2.0).bottom(room);
            assert_eq!(cursor, cells(&line));
            line
        };
        assert_eq!(bottom("Open file: ", "/a/b", 16), "Open file: /a/b");
        assert_eq!(bottom("\u{e9}: ", "/a/long/path", 13), "\u{e9}: \u{2026}ong/path");
        assert_eq!(bottom("Open file: ", "/a/long/path", 20), "Open file: \u{2026}ng/path");
        // In a very narrow window, the input is more useful than the label.
        assert_eq!(bottom("Open file: ", "/a/long/path", 19), "\u{2026}ile: /a/long/path");
        assert_eq!(bottom("Quit anyway? (y/n) ", "", 15), "Qui\u{2026}ay? (y/n) ");
        assert_eq!(bottom("Quit anyway? (y/n) ", "", 20), "Quit anyway? (y/n) ");
        for room in 0..40 {
            assert!(cells(&bottom("Open file: ", "/a/long/path", room)) <= room.max(2), "{room}");
        }
    }

    #[test]
    fn the_cursor_in_a_long_input_stays_in_sight() {
        let label = "File: ";
        let input = "/a/long/path/to/b.rs";
        let bottom = |cursor: usize| {
            let bottom_cursor = Some(label.len() + cursor);
            let bottom = format!("{label}{input}");
            let screen = Screen { bottom, bottom_label: label.len(), bottom_cursor, ..screen() };
            Page::new(&screen, DARK, 2.0).bottom(17)
        };
        assert_eq!(bottom(20), ("File: \u{2026}h/to/b.rs".into(), 16));
        assert_eq!(bottom(18), ("File: \u{2026}h/to/b.rs".into(), 14));
        assert_eq!(bottom(8), ("File: \u{2026}ong/path\u{2026}".into(), 11));
        assert_eq!(bottom(0), ("File: /a/long/p\u{2026}".into(), 6));
        for cursor in 1..20 {
            let (line, cell) = bottom(cursor);
            let next = line.chars().nth(cell).unwrap();
            assert_eq!(input.chars().nth(cursor), Some(next), "{cursor}: {line}");
        }
    }

    #[test]
    fn a_long_path_keeps_its_end() {
        let about = "/a/long/way/one/mod.rs".into();
        let hint = Hint { rest: ".rs".into(), about, is_path: true, count: 1, ..Hint::default() };
        assert_eq!(line(&hint, 17), ".rs   \u{2026}one/mod.rs");
    }

    /// The pane with all choices of a prompt.
    fn with_completions() -> Screen {
        let rows = ["save", "save-all", "page-up"].map(Row::plain).to_vec();
        let details =
            ["C-x C-s  Writes the file.", "C-x s    Writes each file.", "M-v      Moves up."];
        let completions = ModeLine {
            signs: "U:%%-".into(),
            name: "*Completions*".into(),
            part: "All".into(),
            language: "Completions".into(),
            ..ModeLine::default()
        };
        let pane = DocumentationPane {
            rows,
            details: details.map(str::to_owned).to_vec(),
            detail_cell: 10,
            chosen: Some(1),
            height: 3,
            mode: completions,
            ..DocumentationPane::default()
        };
        let layout = layout(3, Some(3));
        let mut screen = Screen { documentation: Some(pane), layout, ..screen() };
        screen.hint = Some(Hint { rest: "ve-all".into(), place: 2, has_pane: true, ..hint() });
        screen
    }

    /// The code actions with the changes of the selected one.
    fn with_preview() -> Screen {
        let mut screen = with_completions();
        let pane = screen.documentation.as_mut().unwrap();
        pane.rows = ["Import `HashMap`", "Qualify `HashMap`"].map(Row::plain).to_vec();
        pane.details = vec!["fix".into(), "fix".into()];
        (pane.detail_cell, pane.chosen, pane.height) = (20, Some(0), 6);
        screen.layout = layout(3, Some(6));
        let line = |kind, text: &str| DiffLine { kind, text: text.into() };
        pane.diff = vec![
            line(DiffKind::Note, "main.rs:1"),
            line(DiffKind::Old, "use std::fmt;"),
            line(DiffKind::New, "use std::{collections::HashMap, fmt};"),
        ];
        pane.diff_row = 3;
        screen
    }

    /// The signature of a call that is too long for the minibuffer.
    fn with_signature() -> Screen {
        let (before, strong) = ("pub fn insert(&mut self, index: usize, ", "element: T");
        let bottom = format!("{before}{strong}, others: impl Iterator<Item = T>)");
        let bottom_strong = before.len()..before.len() + strong.len();
        Screen {
            bottom,
            bottom_strong,
            bottom_label: 0,
            bottom_cursor: None,
            hint: None,
            ..screen()
        }
    }

    #[test]
    fn the_current_parameter_stays_in_sight() {
        let screen = with_signature();
        for room in 0..100 {
            let parts = Page::new(&screen, DARK, 2.0).emphasized(room);
            let line: String = parts.iter().map(|(_, part)| part.as_str()).collect();
            assert!(cells(&line) <= room.max(2), "{room}: {line}");
            assert_eq!(parts[1].0, cells(&parts[0].1));
            assert_eq!(parts[2].0, cells(&parts[0].1) + cells(&parts[1].1));
            if room >= 24 {
                assert_eq!(parts[1].1, "element: T", "{room}: {line}");
            }
        }
        let screen = Screen { bottom_strong: 0..0, ..screen };
        assert_eq!(Page::new(&screen, DARK, 2.0).emphasized(50), []);
    }

    /// A line at the bottom that is too long.
    fn with_long_line() -> Screen {
        let label = "Open file: ";
        let bottom = format!("{label}{}", "/a/long/path".repeat(6));
        let bottom_cursor = Some(cells(&bottom));
        Screen { bottom, bottom_label: label.len(), bottom_cursor, ..screen() }
    }

    fn mode() -> ModeLine {
        ModeLine {
            signs: "U:**-".into(),
            name: "main.rs".into(),
            part: "Bot".into(),
            place: Some((10, 9)),
            branch: Some("main".into()),
            language: "Rust".into(),
            errors: 1,
            is_active: true,
            ..ModeLine::default()
        }
    }

    /// Two panes, one with a server that is loading and one with a server that is off.
    fn with_servers() -> Screen {
        let mark = |state, is_off| {
            vec![ServerMark { program: "rust-analyzer".into(), state: Some(state), is_off }]
        };
        let mut screen = with_documentation();
        screen.mode.servers = mark("not trusted", true);
        let pane = screen.documentation.as_mut().unwrap();
        pane.mode = ModeLine { servers: mark("loading", false), ..mode() };
        screen
    }

    /// A prompt whose input matches nothing.
    fn without_match() -> Screen {
        let bottom = "M-x zoom".to_owned();
        Screen { bottom_cursor: Some(8), bottom, hint: Some(Hint::default()), ..screen() }
    }

    fn pane(slot: Slot, rows: usize, cells: usize) -> PaneLayout {
        PaneLayout::Pane { slot, extent: Extent { rows, shown: rows, cells } }
    }

    fn split(direction: Direction, number: usize, parts: [PaneLayout; 2]) -> PaneLayout {
        let [first, second] = parts.each_ref().map(PaneLayout::extent);
        let extent = match direction {
            Direction::Below => {
                let rows = first.rows + 2 + second.rows;
                Extent { rows, shown: rows, ..first }
            }
            Direction::Beside => Extent { cells: first.cells + 3 + second.cells, ..first },
        };
        PaneLayout::Split { direction, number, extent, parts: Box::new(parts) }
    }

    /// The areas of a file with this many rows, and of a pane below it.
    pub fn layout(rows: usize, tool: Option<usize>) -> PaneLayout {
        let file = pane(Slot::File(0), rows, 60);
        let Some(tool) = tool else { return file };
        split(Direction::Below, 0, [file, pane(Slot::Tool, tool, 60)])
    }

    /// Two files, and a third one below the second. The second one has the keyboard focus.
    fn with_files() -> Screen {
        let mode =
            |name: &str| ModeLine { name: name.into(), is_active: false, errors: 0, ..mode() };
        let [mut file, listing] = [with_marks(), with_listing()];
        file.rows[4].parts[0].text.truncate(38);
        let others = vec![
            FilePane { pane: 0, rows: file.rows, mode: mode("a.rs"), ..FilePane::default() },
            FilePane {
                pane: 2,
                rows: listing.rows,
                is_listing: true,
                mode: mode("work"),
                ..FilePane::default()
            },
        ];
        let right = [pane(Slot::File(1), 7, 37), pane(Slot::File(2), 5, 37)];
        let parts = [pane(Slot::File(0), 14, 47), split(Direction::Below, 1, right)];
        let layout = split(Direction::Beside, 0, parts);
        Screen { pane: 1, others, layout, ..screen() }
    }

    /// The files above a terminal with the keyboard focus.
    fn with_files_and_terminal() -> Screen {
        let Screen { layout, .. } = with_files();
        let layout = split(Direction::Below, 2, [layout, pane(Slot::Tool, 3, 87)]);
        let Screen { terminal, bottom, bottom_label, bottom_cursor, hint, .. } = with_terminal();
        let mode = ModeLine { is_active: false, ..mode() };
        let files = with_files();
        Screen { layout, terminal, bottom, bottom_label, bottom_cursor, hint, mode, ..files }
    }

    fn screen() -> Screen {
        let part = |cell, text: &str, kind| Part { cell, text: text.into(), kind };
        let row = |line, parts: &[Part]| Row { line, parts: parts.to_vec(), ..Row::default() };
        let first = [
            part(0, "fn", Some(Kind::Keyword)),
            part(2, " ", None),
            part(3, "main", Some(Kind::Function)),
            part(7, "() {", None),
        ];
        let second = [
            part(0, "    ", None),
            part(4, "let", Some(Kind::Keyword)),
            part(7, " a: ", None),
            part(11, "u8", Some(Kind::Type)),
            part(13, " = ", None),
            part(16, "\"\u{e9}\"", Some(Kind::Text)),
            part(19, "; ", None),
            part(21, "// 1", Some(Kind::Comment)),
        ];
        let mut rows = vec![row(9, &first), row(10, &second), row(11, &[part(0, "}", None)])];
        rows[1].faults.push(Mark { cells: 16..19, is_error: true });
        rows[1].fringe.has_error = Some(true);
        rows[0].selected.push(3..7);
        rows[1].is_current = true;
        rows[1].cursors = vec![8];
        Screen {
            rows,
            mode: mode(),
            bottom: "M-x sa".into(),
            bottom_label: 4,
            bottom_cursor: Some(6),
            hint: Some(hint()),
            layout: layout(7, None),
            ..Screen::default()
        }
    }

    /// A mode with a block as the cursor, also on a letter with two bytes and at the end of a line.
    fn with_mode() -> Screen {
        let mut screen = Screen { bottom: String::new(), hint: None, ..screen() };
        screen.rows[0].cursors = vec![10];
        screen.rows[1].cursors = vec![17];
        screen.mode.editing = Some("<N>".into());
        Screen { cursor: Cursor::Block, bottom_cursor: None, ..screen }
    }

    /// A theme with the background of the window, which the real window takes from its style.
    pub fn theme(look: &Look) -> Theme {
        let palette = Palette { background: look.grays.window, ..Palette::DARK };
        Theme::custom("Page", palette)
    }

    pub fn simulator<'a>(screen: &'a Screen, look: &'a Look, size: Size) -> Simulator<'a, Input> {
        simulator_of(Page::new(screen, look, 2.0), size)
    }

    #[test]
    fn only_wide_symbols_are_emoji() {
        let family = "\u{1f468}\u{200d}\u{1f4bb}";
        for emoji in [
            "\u{1f44d}",
            "\u{1f44d}\u{1f3fd}",
            "\u{1f1e9}\u{1f1ea}",
            "\u{26a1}",
            family,
            "\u{2764}\u{fe0f}",
        ] {
            assert!(is_emoji(emoji), "{emoji}");
        }
        for other in [
            "\u{2192} bin",
            "\u{1f0a1} ace",
            "a",
            "\u{2764}",
            "\u{2192}",
            "\u{65e5}",
            "e\u{301}",
            "\u{202e}",
            "",
        ] {
            assert!(!is_emoji(other), "{other}");
        }
    }

    fn simulator_of(page: Page<'_>, size: Size) -> Simulator<'_, Input> {
        let settings = Settings {
            fonts: crate::FONTS.map(Into::into).to_vec(),
            default_font: FONT,
            ..Settings::default()
        };
        Simulator::with_size(settings, size, page)
    }

    fn with_terminal() -> Screen {
        let run = |cell, text: &str, fore, back| {
            let width = u16::try_from(text.len()).unwrap();
            Run { cell, text: text.into(), width, fore, back, is_bold: false }
        };
        let grid = Grid {
            rows: vec![
                vec![run(0, "$ cargo check", Hue::Text, Hue::Page)],
                vec![
                    run(0, "error", Hue::Index(9), Hue::Page),
                    run(5, ": expected", Hue::Text, Hue::Page),
                    run(16, "`u8`", Hue::Page, Hue::Text),
                ],
            ],
            cursor: Some((2, 0)),
            ..Grid::default()
        };
        let terminal = TerminalPane { grid, links: Vec::new(), height: 3, is_active: true };
        Screen {
            terminal: Some(terminal),
            mode: ModeLine { is_active: false, ..mode() },
            bottom: String::new(),
            bottom_cursor: None,
            hint: None,
            layout: layout(3, Some(3)),
            ..screen()
        }
    }

    /// The keys that can follow C-x, above the minibuffer.
    fn with_guide(screen: Screen) -> Screen {
        let columns = [
            (0, [("b", "switch-file"), ("d", "dired"), ("k", "close-file")]),
            (18, [("p", "1 key"), ("v", "2 keys"), ("C-c", "quit")]),
            (33, [("C-f", "open-file"), ("C-j", "dired-jump"), ("C-s", "save")]),
        ];
        let piece = |cell, text: &str, tone| Piece { cell, text: text.into(), tone };
        let mut guide = vec![Row::default(); 3];
        for (start, keys) in columns {
            let name = start + keys.iter().map(|(key, _)| key.len()).max().unwrap() + 2;
            for (row, (key, command)) in guide.iter_mut().zip(keys) {
                let pieces = [piece(start, key, Tone::Plain), piece(name, command, Tone::Quiet)];
                row.pieces.extend(pieces);
            }
        }
        let bottom = "C-x-".to_owned();
        let note = "1 of 2, C-h n shows the next page".to_owned();
        Screen { guide, bottom, note, bottom_label: 0, bottom_cursor: None, hint: None, ..screen }
    }

    /// A terminal that names the line of a file.
    fn with_link() -> Screen {
        let mut screen = with_terminal();
        let pane = screen.terminal.as_mut().unwrap();
        let run = Run { text: "main.rs:2:5".into(), width: 11, ..pane.grid.rows[0][0].clone() };
        pane.grid.rows[0] = vec![Run { cell: 4, ..run }];
        let path = "main.rs".into();
        pane.links = vec![Link { row: 0, cells: 4..15, path, line: 2, column: 5 }];
        screen
    }

    fn with_documentation() -> Screen {
        let mut rows = ["fn main()", "", "Starts the program."].map(Row::plain).to_vec();
        rows[0].selected.push(3..10);
        rows[1].selected.push(0..1);
        rows[2].selected.push(0..6);
        (rows[2].cursors, rows[2].is_current) = (vec![6], true);
        let help = ModeLine {
            signs: "U:%%-".into(),
            name: "*help*".into(),
            part: "Top".into(),
            place: Some((3, 7)),
            language: "Help".into(),
            is_active: true,
            ..ModeLine::default()
        };
        let key_help = "q closes it";
        let documentation = DocumentationPane {
            rows,
            height: 3,
            mode: help,
            key_help,
            ..DocumentationPane::default()
        };
        Screen { documentation: Some(documentation), terminal: None, ..with_terminal() }
    }

    /// The output of a terminal as text, with a link to a line of a file.
    fn with_output() -> Screen {
        let mut screen = with_documentation();
        let pane = screen.documentation.as_mut().unwrap();
        let mut rows = ["$ cargo check", "  --> src/main.rs:10:9", "$"].map(Row::plain).to_vec();
        rows[1].links.push(6..22);
        rows[1].is_current = true;
        rows[1].cursors = vec![2, 12];
        pane.rows = rows;
        pane.mode.name = "*terminal*".into();
        pane.mode.part = "Bot".into();
        pane.mode.place = Some((2, 13));
        pane.mode.language = "Terminal text".into();
        pane.key_help = "q returns to the shell";
        screen
    }

    /// A line with a name, and the names that can go on below it.
    fn with_list() -> Screen {
        let part = |cell, text: &str, kind| Part { cell, text: text.into(), kind };
        let mut screen = with_documentation();
        screen.documentation = None;
        screen.layout = layout(7, None);
        screen.mode.is_active = true;
        screen.rows[1].parts = vec![part(0, "    ", None), part(4, "values.pu", None)];
        screen.rows[1].faults.clear();
        screen.rows[1].cursors = vec![13];
        let entries = [
            ("push(\u{2026})", "fn(&mut Vec<T>, T)"),
            ("push_str(\u{2026})", "fn(&mut String, &str)"),
            ("push_within_capacity(\u{2026})", "fn(&mut Vec<T>, T)"),
            ("pull", "module"),
        ];
        let entries = entries.map(|(label, detail)| (label.to_owned(), detail.to_owned()));
        let list = ListPane {
            row: 2,
            is_above: false,
            cell: 11,
            width: 46,
            entries: entries.to_vec(),
            chosen: 1,
        };
        Screen { list: Some(list), ..screen }
    }

    /// Lines with each mark in the strips beside the text.
    fn with_marks() -> Screen {
        let mut screen = with_list();
        screen.list = None;
        let row = |line, text: &str, fringe| Row {
            line,
            parts: vec![Part { cell: 0, text: text.into(), kind: None }],
            fringe,
            ..Row::default()
        };
        let none = Fringe::default();
        screen.rows = vec![
            row(98, "a new line", Fringe { novelty: Some(Novelty::New), ..none }),
            row(99, "another one", Fringe { novelty: Some(Novelty::New), ..none }),
            row(
                100,
                "a changed line with an error",
                Fringe { novelty: Some(Novelty::Changed), has_error: Some(true), ..none },
            ),
            row(
                101,
                "a warning after deleted lines",
                Fringe { has_error: Some(false), is_after_deleted: true, ..none },
            ),
            row(102, &"cut at both edges ".repeat(9)[..56], Fringe { is_cut: [true; 2], ..none }),
            row(100_000, "deleted lines below", Fringe { is_before_deleted: true, ..none }),
        ];
        screen
    }

    /// A folder with each tone, a mark, and a file on its way to the recycle bin.
    fn with_listing() -> Screen {
        let quiet = |cell, text: &str| (cell, text.to_owned(), Tone::Quiet);
        let row = |line, pieces: Vec<(usize, String, Tone)>| Row {
            line,
            pieces: pieces
                .into_iter()
                .map(|(cell, text, tone)| Piece { cell, text, tone })
                .collect(),
            ..Row::default()
        };
        let own = |cell, text: &str, tone| (cell, text.to_owned(), tone);
        let mut rows = vec![
            row(1, vec![own(2, "/home/work:", Tone::Plain)]),
            row(
                2,
                vec![
                    own(2, "src", Tone::Folder),
                    own(5, "/", Tone::Folder),
                    own(13, "M", Tone::Changed),
                    quiet(22, "Sep  9 12:00"),
                ],
            ),
            row(3, vec![quiet(2, "target"), quiet(8, "/"), quiet(22, "Sep  9 12:00")]),
            row(
                4,
                vec![
                    own(0, "*", Tone::Changed),
                    own(2, "a.rs", Tone::Changed),
                    own(12, "??", Tone::New),
                    quiet(17, "700"),
                    quiet(22, "Sep 12  2001"),
                ],
            ),
            row(
                5,
                vec![
                    own(0, "D", Tone::Danger),
                    own(2, "b.rs", Tone::Danger),
                    own(12, "\u{2192} recycle bin", Tone::Danger),
                ],
            ),
        ];
        rows[3].is_current = true;
        rows[3].cursors = vec![2];
        let mode = ModeLine {
            signs: "U:%%-".into(),
            name: "work".into(),
            place: None,
            language: "Dired by name".into(),
            errors: 0,
            ..mode()
        };
        let bottom = "Move b.rs to the recycle bin? (y/n) ".to_owned();
        Screen {
            rows,
            is_listing: true,
            mode,
            bottom_cursor: Some(bottom.len()),
            bottom,
            hint: None,
            ..screen()
        }
    }

    /// A picture whose first rows are above the window, one in the middle of the text, and one
    /// whose last rows are below the window.
    fn with_pictures() -> Screen {
        let checks = |width: u32, height: u32| {
            let pixel = |index: u32| {
                let (x, y) = (index % width, index / width);
                let part = |at: u32, all: u32| u8::try_from(at * 255 / all).unwrap();
                let is_dark = (x / 16 + y / 16) % 2 == 0;
                [part(x, width), part(y, height), if is_dark { 60 } else { 160 }, 255]
            };
            Picture::new(width, height, (0..width * height).flat_map(pixel).collect::<Vec<_>>())
        };
        let rows = |width, height, cell| {
            let picture = checks(width, height).unwrap();
            let area = text_editor_interface::picture::area(picture.size(), [30, 8]);
            let row = |picture| Row { pictures: vec![picture], ..Row::default() };
            PictureRow::all(&picture, cell, area).map(row).collect::<Vec<_>>()
        };
        let mut all = rows(160, 80, 0).split_off(2);
        all.push(Row::plain("Between two pictures"));
        all.extend(rows(84, 40, 4));
        all.push(Row::plain("Below"));
        all.extend(rows(400, 200, 20));
        Screen { above: Vec::new(), below: Vec::new(), rows: all, is_listing: true, ..screen() }
    }

    /// The same listing in a theme with icons, and with a file for each icon.
    fn with_icons() -> Screen {
        let mut screen = with_listing();
        for (index, name) in ["notes.txt", "photo.png", "a.zip"].into_iter().enumerate() {
            let piece = |cell, text: &str, tone| Piece { cell, text: text.into(), tone };
            let pieces = vec![piece(2, name, Tone::Plain), piece(22, "Sep 12  2001", Tone::Quiet)];
            screen.rows.push(Row { line: index + 6, pieces, ..Row::default() });
        }
        let icons = [Icon::Folder, Icon::Folder, Icon::Code, Icon::Code];
        let icons = icons.into_iter().chain([Icon::File, Icon::Picture, Icon::Archive]);
        for (row, icon) in screen.rows.iter_mut().skip(1).zip(icons) {
            row.icon = Some(RowIcon { cell: 2, icon, is_ignored: row.line == 3 });
            for piece in row.pieces.iter_mut().filter(|piece| piece.cell >= 2) {
                piece.cell += 3;
            }
            row.cursors.iter_mut().for_each(|cell| *cell += 3);
        }
        screen
    }

    /// An accepted entry with its first argument selected.
    fn with_place() -> Screen {
        let mut screen = with_list();
        screen.list = None;
        screen.rows[1].parts[1].text = "values.push(value)".into();
        screen.rows[1].selected.push(16..21);
        screen.rows[1].cursors = vec![21];
        screen
    }

    /// A search with the mark, with matches on each color of the code and on the other lines.
    fn with_matches() -> Screen {
        let mut screen = screen();
        let found = |cells| Found { cells, index: 0, is_current: false };
        screen.rows[0].found = vec![found(0..2), found(5..11)];
        screen.rows[0].selected[0] = 3..11;
        screen.rows[1].selected.push(0..19);
        screen.rows[1].found = vec![
            found(4..7),
            found(8..13),
            Found { cells: 16..19, index: 0, is_current: true },
            found(21..25),
        ];
        screen.rows[1].faults.clear();
        screen.rows[1].fringe.has_error = None;
        screen.rows[1].cursors = vec![19];
        let bottom = "Search: let u8".to_owned();
        let note = "3 of 6".into();
        Screen { bottom_cursor: Some(bottom.len()), bottom, note, hint: None, ..screen }
    }

    /// A replacement of `u8`, with the new text after each match.
    fn with_replacement() -> Screen {
        let mut screen = with_matches();
        for row in &mut screen.rows {
            row.selected.clear();
            row.cursors.clear();
            row.found.truncate(1);
        }
        screen.rows[1].found[0].is_current = true;
        for (row, new) in screen.rows.iter_mut().zip(["pub fn", "count"]) {
            row.show_replaced(60, |_| Some(new.to_owned()));
        }
        let hint = Hint {
            about: "RET replace, C-RET all, C-s skip".into(),
            place: 1,
            count: 1,
            has_pane: true,
            ..Hint::default()
        };
        let bottom = "Replace let with: count".to_owned();
        let (bottom_cursor, note) = (Some(bottom.len()), "1 of 2".into());
        Screen { bottom, bottom_cursor, note, hint: Some(hint), ..screen }
    }

    /// A merge conflict with the names of the branches, a selection and a match in it.
    fn with_conflict() -> Screen {
        let row = |line, text: &str, kind, version| Row {
            line,
            parts: vec![Part { cell: 0, text: text.into(), kind }],
            version,
            ..Row::default()
        };
        let (upper, lower) = (Some(Version::Upper), Some(Version::Lower));
        let mut rows = vec![
            row(4, "        main", Some(Kind::Comment), upper),
            row(5, "let limit = 40;", None, upper),
            row(6, "", None, None),
            row(7, "let limit = 25;", None, lower),
            row(8, "let first = true;", None, lower),
            row(9, "        origin/main", Some(Kind::Comment), lower),
        ];
        (rows[1].is_current, rows[1].cursors) = (true, vec![0]);
        rows[1].found = vec![Found { cells: 4..9, index: 0, is_current: false }];
        rows[3].selected.push(4..9);
        let bottom = "Conflict 1 of 1. Take main (u), origin/main (l) or both (b)? ".to_owned();
        let bottom_cursor = Some(bottom.len());
        Screen { rows, bottom_label: bottom.len(), bottom, bottom_cursor, hint: None, ..screen() }
    }

    /// Labels of one and of two letters, where the text below them is gray.
    /// A document with a cell that can run, a running one, a waiting one, and one with a long first line.
    fn with_buttons() -> Screen {
        let button = |cell, label: &str, icon| {
            let command = (label != "Waiting").then(|| "studio-run".to_owned());
            Some(RowButton { cell, icon, label: label.into(), command })
        };
        let row = |line: usize, text: &str, kind| Row {
            line,
            parts: vec![Part { cell: 0, text: text.into(), kind }],
            ..Row::default()
        };
        let fence =
            |line, text: &str, button| Row { button, ..row(line, text, Some(Kind::Keyword)) };
        let mut rows = vec![
            fence(1, "```{python}", button(13, "Run", Some(ButtonIcon::Start))),
            row(2, "total = sum(range(10))", None),
            fence(3, "```{python}", button(13, "Stop", Some(ButtonIcon::Stop))),
            row(4, "slow(total)", None),
            fence(5, "```{python}", button(13, "Waiting", None)),
            row(6, "total", None),
            fence(7, "```{python, fig.cap=\"The to", button(29, "Run", Some(ButtonIcon::Start))),
            row(8, "plot(total)", None),
        ];
        rows[6].is_current = true;
        Screen { rows, bottom: String::new(), bottom_cursor: None, hint: None, ..screen() }
    }

    fn with_labels() -> Screen {
        let mut screen = screen();
        for row in &mut screen.rows {
            row.is_dimmed = true;
            row.selected.clear();
        }
        for (row, cell, text) in [(0, 0, "s"), (0, 5, "ma"), (1, 4, "a"), (1, 16, "d")] {
            let row = &mut screen.rows[row];
            row.clear(&(cell..cell + text.len()));
            row.labels.push(Label { cell, text: text.into() });
        }
        let bottom = "Go to letters: le".to_owned();
        Screen { bottom_cursor: Some(bottom.len()), bottom, hint: None, ..screen }
    }

    /// Color values, of which two have the color of the page of a version and one is selected.
    fn with_swatches() -> Screen {
        let row = |line: usize, value: &str, color| {
            let part = |cell, text: &str, kind| Part { cell, text: text.into(), kind };
            let name = ["page", "text", "accent", "warning"][line - 1];
            Row {
                line,
                parts: vec![
                    part(0, &format!("{name:8}= \""), None),
                    part(11, value, Some(Kind::Text)),
                    part(18, "\"", None),
                ],
                swatches: vec![Swatch { cells: 11..18, color }],
                ..Row::default()
            }
        };
        let mut rows = vec![
            row(1, "#ffffff", Rgb(255, 255, 255)),
            row(2, "#1d1d20", Rgb(0x1d, 0x1d, 0x20)),
            row(3, "#3584e4", Rgb(0x35, 0x84, 0xe4)),
            row(4, "#e5a50a", Rgb(0xe5, 0xa5, 0x0a)),
        ];
        rows[3].selected.push(11..18);
        // The lines of a view consist of pieces.
        let parts = std::mem::take(&mut rows[2].parts).into_iter();
        let piece = |part: Part| Piece { cell: part.cell, text: part.text, tone: Tone::Plain };
        rows[2].pieces = parts.map(piece).collect();
        Screen { rows, bottom: String::new(), bottom_cursor: None, hint: None, ..screen() }
    }

    /// A file that has just gone down by a page.
    fn after_a_scroll() -> [Screen; 2] {
        let row = |line: usize| Row {
            line,
            parts: vec![Part { cell: 0, text: format!("line {line}"), kind: None }],
            cursors: if line == 12 { vec![0] } else { Vec::new() },
            is_current: line == 12,
            ..Row::default()
        };
        let rows = |first: usize| (first..first + 7).map(row).collect::<Vec<_>>();
        let old = Screen {
            rows: rows(1),
            bottom: String::new(),
            bottom_cursor: None,
            hint: None,
            ..screen()
        };
        let moves = Moves { text: Some(1), ..Moves::default() };
        let (above, below) = (rows(1), rows(15));
        let new = Screen { rows: rows(8), top: 7, above, below, moves, ..old.clone() };
        [old, new]
    }

    /// A file before and after a terminal opens and pushes the text.
    fn after_an_opening() -> [Screen; 2] {
        let [old, _] = after_a_scroll();
        let moves = Moves { pane: Some(1), text: Some(1), ..Moves::default() };
        let rows = |lines: Range<usize>| old.rows[lines].to_vec();
        let (above, below) = (rows(0..4), Vec::new());
        let new = Screen { rows: rows(4..7), top: 4, above, below, moves, ..with_terminal() };
        [old, new]
    }

    /// A file with an open terminal at rest, and just after the terminal closes.
    fn after_a_closing() -> [Screen; 2] {
        let [closed, open] = after_an_opening();
        let rows = closed.rows[..3].to_vec();
        let old = Screen { rows, top: 0, above: Vec::new(), moves: Moves::default(), ..open };
        let leaving = old.terminal.clone().map(Pane::Terminal);
        let moves = Moves { pane: Some(2), text: Some(2), ..Moves::default() };
        [old, Screen { leaving, moves, layout: layout(8, None), ..closed }]
    }

    /// A file before and after a jump to its second line.
    fn after_a_jump() -> [Screen; 2] {
        let moves = Moves { pulse: Some(1), ..Moves::default() };
        [screen(), Screen { moves, ..screen() }]
    }

    fn fading(new: Screen) -> [Screen; 2] {
        let moves = Moves { list: Some(1), ..Moves::default() };
        let old = Screen { list: None, hint: None, ..new.clone() };
        [old, Screen { moves, ..new }]
    }

    /// Draws a screen in both tones, puts the pictures into a folder if there is one, and compares
    /// them with those of the tests.
    pub fn assert_picture(name: &str, screen: &Screen, size: (f32, f32), moment: Option<&Motion>) {
        assert_picture_in([DARK, LIGHT], name, screen, size, moment);
    }

    fn assert_picture_in(
        looks: [&Look; 2],
        name: &str,
        screen: &Screen,
        size: (f32, f32),
        moment: Option<&Motion>,
    ) {
        for (tone, look) in ["dark", "light"].into_iter().zip(looks) {
            let page = Page { moment: moment.copied(), ..Page::new(screen, look, 2.0) };
            let mut window = simulator_of(page, Size::from(size));
            assert_snapshot(&mut window, look, &format!("{name}-{tone}"));
        }
    }

    /// Compares a window with the picture of this name.
    fn assert_snapshot(window: &mut Simulator<'_, Input>, look: &Look, name: &str) {
        let picture = window.snapshot(&theme(look)).unwrap();
        if let Ok(folder) = std::env::var("TEXT_EDITOR_PICTURES") {
            picture.matches_image(format!("{folder}/{name}.png")).unwrap();
        }
        let file = format!("{}/tests/{name}.png", env!("CARGO_MANIFEST_DIR"));
        assert!(picture.matches_image(file).unwrap(), "{name}");
    }

    #[test]
    fn the_window_looks_as_it_did() {
        for (name, screen, width, height) in vec![
            ("commands", screen(), 480.0, 200.0),
            ("terminal", with_terminal(), 480.0, 220.0),
            ("link", with_link(), 480.0, 220.0),
            ("documentation", with_documentation(), 480.0, 220.0),
            ("output", with_output(), 720.0, 220.0),
            ("list", with_list(), 600.0, 200.0),
            ("place", with_place(), 600.0, 200.0),
            ("marks", with_marks(), 560.0, 200.0),
            ("completions", with_completions(), 480.0, 220.0),
            ("preview", with_preview(), 480.0, 280.0),
            ("long-line", with_long_line(), 480.0, 200.0),
            ("signature", with_signature(), 480.0, 200.0),
            ("no-match", without_match(), 480.0, 200.0),
            ("dired", with_listing(), 480.0, 200.0),
            ("search", with_matches(), 480.0, 200.0),
            ("replace", with_replacement(), 600.0, 200.0),
            ("labels", with_labels(), 480.0, 200.0),
            ("conflict", with_conflict(), 600.0, 200.0),
            ("swatches", with_swatches(), 480.0, 200.0),
            ("servers", with_servers(), 760.0, 240.0),
            ("pictures", with_pictures(), 480.0, 250.0),
            ("guide", with_guide(screen()), 600.0, 200.0),
            ("mode", with_mode(), 480.0, 200.0),
            ("guide-terminal", with_guide(with_terminal()), 600.0, 260.0),
            ("files", with_files(), 760.0, 330.0),
            ("files-terminal", with_files_and_terminal(), 760.0, 430.0),
        ] {
            assert_picture(name, &screen, (width, height), None);
        }
    }

    #[test]
    fn each_color_of_a_mode_line_can_be_read() {
        for look in looks() {
            let (active, idle) = (look.grays.bar, look.grays.idle_bar);
            let (ink, idle_ink) = (look.on_bar(active), look.on_bar(idle));
            for (back, text, ink) in [(active, ink.text, ink), (idle, idle_ink.quiet, idle_ink)] {
                for color in [text, ink.error, ink.warning] {
                    let contrast = color.relative_contrast(back);
                    assert!(contrast >= 4.5, "{color:?} on {back:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn a_theme_draws_round_panes() {
        let [dark, light] = &adwaita();
        for (name, screen, width, height) in [
            ("adwaita-documentation", with_documentation(), 480.0, 260.0),
            ("adwaita-terminal", with_terminal(), 480.0, 260.0),
            ("adwaita-list", with_list(), 600.0, 240.0),
            ("adwaita-marks", with_marks(), 584.0, 240.0),
            ("adwaita-completions", with_completions(), 480.0, 260.0),
            ("adwaita-dired", with_icons(), 480.0, 260.0),
            ("adwaita-guide", with_guide(screen()), 600.0, 240.0),
            ("adwaita-question", with_question(), 600.0, 240.0),
            ("adwaita-files", with_files(), 780.0, 380.0),
            ("adwaita-files-terminal", with_files_and_terminal(), 780.0, 490.0),
        ] {
            assert_picture_in([dark, light], name, &screen, (width, height), None);
        }
        let [old, new] = after_an_opening();
        let moment = between(&old, &new, 25);
        assert_picture_in([dark, light], "adwaita-opening", &new, (480.0, 260.0), Some(&moment));
    }

    #[test]
    fn a_theme_draws_beveled_panes() {
        let [dark, light] = &bevel();
        for (name, screen, width, height) in [
            ("bevel-documentation", with_documentation(), 500.0, 260.0),
            ("bevel-terminal", with_terminal(), 500.0, 260.0),
            ("bevel-list", with_list(), 600.0, 240.0),
            ("bevel-dired", with_icons(), 500.0, 260.0),
            ("bevel-guide", with_guide(screen()), 600.0, 240.0),
            ("bevel-question", with_question(), 700.0, 240.0),
            ("bevel-files", with_files(), 780.0, 350.0),
            ("bevel-question-narrow", with_long_question(), 450.0, 240.0),
            ("bevel-mode-narrow", with_narrow_mode(), 330.0, 200.0),
        ] {
            assert_picture_in([dark, light], name, &screen, (width, height), None);
        }
        let [old, new] = after_an_opening();
        let moment = between(&old, &new, 25);
        assert_picture_in([dark, light], "bevel-opening", &new, (500.0, 260.0), Some(&moment));
    }

    fn with_question() -> Screen {
        let bottom = "Trust ~/work and start rust-analyzer? C-c y for yes, C-c n for no".into();
        Screen { bottom, bottom_cursor: None, has_question: true, ..screen() }
    }

    /// A question in a window that is too narrow for one line.
    fn with_long_question() -> Screen {
        let guide = vec![Row::plain("Allow the Rust plugin to run rust-analyzer?")];
        let bottom = "C-c y for yes, C-c n for no".to_owned();
        Screen { guide, bottom, hint: None, note: String::new(), ..with_question() }
    }

    /// A mode line that is too wide for its window.
    fn with_narrow_mode() -> Screen {
        let loading = ServerMark { program: "ra".into(), state: Some("loading"), is_off: false };
        let mode = ModeLine { servers: vec![loading], ..mode() };
        Screen { mode, hint: None, note: String::new(), ..screen() }
    }

    #[test]
    fn a_question_can_be_read_on_its_light() {
        for Look { grays, .. } in themes() {
            let back = mix(grays.page, grays.glow.unwrap(), GLOW);
            assert!(grays.text.relative_contrast(back) >= 4.5);
        }
    }

    /// Returns the color that a transparent color creates on a background.
    fn mix(back: Color, color: Color, alpha: f32) -> Color {
        let of = |back: f32, color: f32| back + (color - back) * alpha;
        Color::from_rgb(of(back.r, color.r), of(back.g, color.g), of(back.b, color.b))
    }

    /// The contrast of 7:1 is the level AAA of WCAG. The pattern has every color of a theme, so a new
    /// one must get a place here. The colors of a program in the terminal are not in a theme.
    #[test]
    fn each_text_of_modus_has_a_contrast_of_7_on_each_background_behind_it() {
        for Look { grays, .. } in modus() {
            let Grays {
                window,
                page,
                text,
                quiet,
                line,
                selection,
                found,
                found_now,
                bar,
                idle_bar,
                list,
                divider,
                edge: _,
                glow,
                error,
                warning,
                accent,
                keyword,
                kind,
                function,
                string,
                constant,
                comment,
            } = grays;
            let code = [text, keyword, kind, function, string, constant, comment];
            let signs = [quiet, error, warning, accent];
            // After a jump, the color of the current line starts as the one of the selection.
            let after_a_jump =
                (0..=10_u8).map(|tenth| mix(line, selection, f32::from(tenth) / 10.0));
            let rows = [window, page, line, selection, found, found_now];
            let lit = mix(page, glow.unwrap(), GLOW);
            for (colors, backs) in [
                ([&code[..], &signs].concat(), rows.into_iter().chain(after_a_jump).collect()),
                // The bracket at the cursor and its partner. Those in strings do not count, and the
                // others have the color of the text, or of the attribute around them.
                (vec![text, comment], vec![divider]),
                ([&[text], &signs[..]].concat(), vec![bar, idle_bar]),
                (vec![text, quiet], vec![list, lit]),
            ] {
                for color in &colors {
                    for back in &backs {
                        let contrast = color.relative_contrast(*back);
                        assert!(contrast >= 7.0, "{color:?} on {back:?} has {contrast}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_click_on_the_list_of_a_theme_reaches_the_row_below_the_mouse() {
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        for look in themes() {
            let Space { gap, pad, line, .. } = look.space;
            let rim = look.space.rim();
            let click = |screen: &Screen, y| {
                let mut window = simulator(screen, &look, Size::new(600.0, 300.0));
                window.point_at(Point::new(gap + pad + gutter(8.4) + 8.4 * 12.0, gap + pad + y));
                window.simulate([press.clone()]);
                window.into_messages().collect::<Vec<_>>()
            };
            let mut screen = with_list();
            for (y, row) in [(0.0, 0), (rim + line - 1.0, 0), (rim + line + 1.0, 1)] {
                assert_eq!(click(&screen, 2.0 * line + y), [Input::ClickList(row)]);
            }
            let above = click(&screen, 2.0 * line - 1.0);
            assert!(matches!(above[..], [Input::Click { row: 1, .. }]));
            // A list above the cursor ends where its row starts.
            screen.list.as_mut().unwrap().is_above = true;
            assert_eq!(click(&screen, 6.0 * line - rim - 1.0), [Input::ClickList(3)]);
            let below = click(&screen, 6.0 * line + 1.0);
            assert!(matches!(below[..], [Input::Click { row: 6, .. }]));
        }
    }

    /// A changed file above its documentation, with a value in each field that is not always
    /// visible.
    fn with_full_mode_line() -> Screen {
        let mut screen = with_documentation();
        screen.mode = ModeLine {
            folder: "~/text-editor/crates/text-editor/src".into(),
            state: FileState { is_changed: true, ..FileState::default() },
            warnings: 2,
            notes: vec!["1 outdated".into()],
            is_active: false,
            ..mode()
        };
        screen
    }

    #[test]
    fn the_mode_lines_of_the_plugin_look_as_they_did() {
        let [dark, light] = &adwaita();
        let [bevel_dark, bevel_light] = &bevel();
        let plugin = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/themes/adwaita-mode-line");
        let with = |look: &Look, name: &str| {
            let text = std::fs::read_to_string(format!("{plugin}/{name}.toml")).unwrap();
            look.clone().with_mode_line(Arc::new(ModeLineFile::read(&text).unwrap()))
        };
        let screen = with_full_mode_line();
        for (picture, name, looks, width) in [
            ("mode-line-status-bar", "status-bar", [dark, light], 800.0),
            ("mode-line-header-bar", "header-bar", [dark, light], 800.0),
            ("mode-line-rounded-bar", "rounded-bar", [dark, light], 800.0),
            ("mode-line-narrow", "status-bar", [dark, light], 330.0),
            ("mode-line-plain", "status-bar", [DARK, LIGHT], 800.0),
            ("mode-line-bevel", "status-bar", [bevel_dark, bevel_light], 800.0),
            ("mode-line-bevel-inset", "rounded-bar", [bevel_dark, bevel_light], 800.0),
        ] {
            let [dark, light] = looks.map(|look| with(look, name));
            assert_picture_in([&dark, &light], picture, &screen, (width, 260.0), None);
        }
    }

    #[test]
    fn each_text_of_a_theme_can_be_read() {
        for Look { grays, .. } in themes() {
            let Grays { page, line, list, window, selection, .. } = grays;
            let on = [
                (grays.text, vec![page, line, list, window, selection]),
                (grays.quiet, vec![page, line, list, window]),
                (grays.accent, vec![page, line]),
                (grays.error, vec![page, line]),
            ];
            for (color, backs) in on {
                for back in backs {
                    let contrast = color.relative_contrast(back);
                    assert!(contrast >= 4.5, "{color:?} on {back:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn a_click_in_a_theme_reaches_the_row_below_the_mouse() {
        let [look, _] = &adwaita();
        let Space { gap, pad, line, bar, .. } = look.space;
        let screen = with_documentation();
        let click = |x, y| {
            let mut window = simulator(&screen, look, Size::new(480.0, 260.0));
            window.point_at(Point::new(x, y));
            window.simulate(click(mouse::Button::Left));
            window.into_messages().filter(|input| *input != Input::Release).collect::<Vec<_>>()
        };
        let start = gap + pad;
        let in_text = start + gutter(8.4) + 8.4 * 3.0;
        let text = |row| [Input::Click { row, cell: 3, extend: false }];
        assert_eq!(click(in_text, start + 0.5 * line), text(0));
        assert_eq!(click(in_text, start + 1.5 * line), text(1));
        assert_eq!(click(in_text, 1.0), text(0));
        // From below: the gap, the minibuffer, the mode line of the pane, and its rows.
        let end = 260.0 - gap - bar - bar;
        assert_eq!(click(start, end + 1.0), [Input::ClickPane(None)]);
        assert_eq!(click(start, end - 1.0), [Input::ClickPane(Some((2, 0)))]);
        let top = end - 3.0 * line;
        assert_eq!(click(start, top + 1.0), [Input::ClickPane(Some((0, 0)))]);
        assert_eq!(click(start, top - pad - gap - 1.0), [Input::ClickMode]);
    }

    /// The middle of the button of a row in [`with_buttons`].
    fn on_button(look: &Look, row: usize) -> Point {
        let Space { gap, pad, line, .. } = look.space;
        let start = gap + pad;
        Point::new(start + gutter(8.4) + 8.4 * 16.0, start + (float(row) + 0.5) * line)
    }

    #[test]
    fn the_buttons_look_as_they_did() {
        let screen = with_buttons();
        let size = Size::new(420.0, 220.0);
        for (name, looks) in
            [("buttons", [DARK.clone(), LIGHT.clone()]), ("buttons-bevel", bevel())]
        {
            for (tone, look) in ["dark", "light"].into_iter().zip(&looks) {
                let mut window = simulator(&screen, look, size);
                window.point_at(on_button(look, 2));
                assert_snapshot(&mut window, look, &format!("{name}-{tone}"));
            }
        }
    }

    #[test]
    fn the_text_of_a_button_has_a_contrast_of_4_5() {
        for look in looks() {
            let grays = look.grays;
            for (page, touch) in [grays.page, grays.line]
                .into_iter()
                .flat_map(|page| [Touch::None, Touch::Over, Touch::Held].map(|touch| (page, touch)))
            {
                let back = mix(page, grays.text, touch.tint());
                let contrast = grays.text.relative_contrast(back);
                assert!(contrast >= 4.5, "{touch:?} on {page:?} has {contrast}");
                // WCAG asks for 3:1 for an icon.
                for icon in [grays.string, grays.error] {
                    let contrast = icon.relative_contrast(back);
                    assert!(contrast >= 3.0, "{icon:?} {touch:?} on {page:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn a_click_on_a_button_is_not_a_click_in_the_text() {
        let screen = with_buttons();
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        for look in [DARK, &adwaita()[0]] {
            let inputs = |events: &[Event], at| {
                let mut window = simulator(&screen, look, Size::new(420.0, 260.0));
                window.point_at(at);
                window.simulate(events.to_vec());
                window.into_messages().collect::<Vec<_>>()
            };
            for row in [0, 2] {
                let found = inputs(&[press.clone(), release.clone()], on_button(look, row));
                assert_eq!(found, [Input::ClickButton(row)]);
            }
            let twice = [&press, &release, &press, &release].map(Clone::clone);
            assert_eq!(inputs(&twice, on_button(look, 0)), [Input::ClickButton(0)]);
            // A state is not a button, and the space between the text and the button belongs to the text.
            let click = |row, cell| Input::Click { row, cell, extend: false };
            assert_eq!(inputs(std::slice::from_ref(&press), on_button(look, 4)), [click(4, 16)]);
            let before = on_button(look, 0) - Vector::new(8.4 * 4.0, 0.0);
            assert_eq!(inputs(std::slice::from_ref(&press), before), [click(0, 12)]);
        }
    }

    /// Returns a look with a mode line of this height.
    fn with_mode_line(look: &Look, height: u8) -> Look {
        let file = format!(
            "about = 'A bar'\nleft = [[{{ field = 'name' }}]]\nright = []\n\
            space = {{ height = {height}, text = 12, gap = 18, near = 6 }}\n\
            bar = {{ active = 'bar', idle = 'idle-bar' }}"
        );
        look.clone().with_mode_line(Arc::new(ModeLineFile::read(&file).unwrap()))
    }

    #[test]
    fn a_click_reaches_a_mode_line_of_another_height() {
        let screen = with_documentation();
        for (look, height) in [(&adwaita()[0], 24), (DARK, 24), (DARK, 40)] {
            let own = with_mode_line(look, height);
            let Space { gap, pad, line, bar, .. } = own.space;
            let click = |y| {
                let mut window = simulator(&screen, &own, Size::new(480.0, 300.0));
                window.point_at(Point::new(gap + pad, y));
                window.simulate(click(mouse::Button::Left));
                window.into_messages().filter(|input| *input != Input::Release).collect::<Vec<_>>()
            };
            let height = f32::from(height);
            let end = 300.0 - gap - bar - height;
            assert_eq!(click(end + 1.0), [Input::ClickPane(None)]);
            assert_eq!(click(end - 1.0), [Input::ClickPane(Some((2, 0)))]);
            let file_end = end - 3.0 * line - pad - gap - height;
            assert_eq!(click(file_end + 1.0), [Input::ClickMode]);
            assert_eq!(click(file_end + height - 1.0), [Input::ClickMode]);
            assert!(matches!(click(file_end - 1.0)[..], [Input::Click { .. }]));
        }
    }

    #[test]
    fn a_mode_line_and_the_gap_above_it_are_not_higher_than_two_rows() {
        let [look, _] = &adwaita();
        let own = with_mode_line(look, 40);
        let Space { gap, pad, line, mode, .. } = own.space;
        assert_eq!(gap + pad + mode, 2.0 * line);
        assert_eq!(own.space.bar, look.space.bar);
    }

    #[test]
    fn each_tone_of_a_mode_line_can_be_read() {
        for look in looks() {
            for back in [look.grays.bar, look.grays.idle_bar] {
                let ink = look.on_bar(back);
                for color in [ink.quiet, ink.accent, ink.error, ink.warning] {
                    let contrast = color.relative_contrast(back);
                    assert!(contrast >= 4.5, "{color:?} on {back:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn each_color_of_a_text_can_be_read_in_a_conflict() {
        for Look { grays, .. } in looks() {
            let Grays { text, keyword, kind, function, string, constant, comment, .. } = grays;
            for (row, color) in [grays.page, grays.line]
                .into_iter()
                .flat_map(|row| [(row, grays.found), (row, grays.selection)])
            {
                let back = mix(row, color, VERSION);
                for color in [text, keyword, kind, function, string, constant, comment] {
                    let contrast = color.relative_contrast(back);
                    assert!(contrast >= 4.5, "{color:?} on {back:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn each_color_of_a_text_can_be_read_on_a_match() {
        for Look { grays, .. } in looks() {
            let Grays { text, quiet, error, keyword, kind, .. } = grays;
            let Grays { function, string, constant, comment, .. } = grays;
            for back in [grays.found, grays.found_now] {
                for color in
                    [text, quiet, error, keyword, kind, function, string, constant, comment]
                {
                    let contrast = color.relative_contrast(back);
                    assert!(contrast >= 4.5, "{color:?} on {back:?} has {contrast}");
                }
            }
        }
    }

    #[test]
    fn a_long_input_leaves_the_note_in_sight() {
        let mut screen = with_matches();
        let bottom = |screen: &Screen, room| Page::new(screen, DARK, 2.0).bottom(room).0;
        assert_eq!(bottom(&screen, 40), "Search: let u8");
        assert_eq!(bottom(&screen, 20), "\u{2026}h: let u8");
        screen.note = "0123456789".repeat(9);
        assert_eq!(Page::new(&screen, DARK, 2.0).note(20), "012345678\u{2026}");
        assert_eq!(bottom(&screen, 20), "\u{2026}et u8");
    }

    /// The letters of other fonts have a width of their own.
    #[test]
    fn a_letter_after_wide_ones_is_at_its_cell() {
        let text = "ab\u{65e5}\u{672c}\u{1f44d}\u{1f3fd}ce\u{301}\u{1f980}";
        let expected = [
            (0, "ab"),
            (2, "\u{65e5}"),
            (4, "\u{672c}"),
            (6, "\u{1f44d}\u{1f3fd}"),
            (8, "ce\u{301}"),
            (10, "\u{1f980}"),
        ];
        assert_eq!(pieces(text), expected);
        assert_eq!(pieces("let a = 1;"), [(0, "let a = 1;")]);
    }

    #[test]
    fn a_paragraph_separator_before_a_letter_from_right_to_left_is_drawn() {
        for end in ["\n", "\r", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2028}", "\u{2029}"] {
            let mut screen = screen();
            screen.bottom = format!("Hello{end}\u{5d0}\u{5d1}{end}end");
            let page = Page::new(&screen, DARK, 2.0);
            let mut window = simulator_of(page, Size::new(480.0, 200.0));
            assert!(window.snapshot(&theme(DARK)).is_ok(), "{end:?}");
        }
    }

    /// The cells of a letter differ from its bytes and its characters.
    #[test]
    fn each_shape_of_a_cursor_is_drawn_at_each_cell() {
        for shape in [Cursor::Bar, Cursor::Block, Cursor::Underline] {
            let mut screen = Screen { cursor: shape, ..with_mode() };
            screen.rows[1].parts[5].text = "\"\u{65e5}e\u{301}\u{1f44d}\u{1f3fd}".into();
            screen.rows[1].cursors = (0..40).collect();
            for bottom_cursor in [None, Some(4), Some(6), Some(8)] {
                screen.bottom = "M-x \u{65e5}a".into();
                screen.bottom_cursor = bottom_cursor;
                let page = Page::new(&screen, DARK, 2.0);
                let mut window = simulator_of(page, Size::new(480.0, 200.0));
                assert!(window.snapshot(&theme(DARK)).is_ok());
            }
        }
    }

    #[test]
    fn bold_letters_of_a_terminal_are_drawn_bold() {
        let picture = |is_bold| {
            let mut screen = with_terminal();
            screen.terminal.as_mut().unwrap().grid.rows[1][0].is_bold = is_bold;
            simulator(&screen, DARK, Size::new(480.0, 220.0)).snapshot(&theme(DARK)).unwrap()
        };
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("plain.png");
        // The first look makes the file.
        for (is_bold, is_same) in [(false, true), (false, true), (true, false)] {
            assert_eq!(picture(is_bold).matches_image(&file).unwrap(), is_same);
        }
    }

    #[test]
    fn letters_move_by_pixels_of_the_screen() {
        let screen = screen();
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let page = Page::new(&screen, DARK, scale);
            for step in 0..200_u16 {
                let place = page.on_pixel(f32::from(step) * 0.37 - 30.0) * scale;
                assert!((place - place.round()).abs() < 0.001, "{place} at {scale}");
            }
        }
    }

    #[test]
    fn a_movement_looks_as_it_did() {
        let check = |name, [old, new]: [Screen; 2], time, width, height| {
            assert_picture(name, &new, (width, height), Some(&between(&old, &new, time)));
        };
        check("glide", after_a_scroll(), 30, 480.0, 200.0);
        check("opening", after_an_opening(), 25, 480.0, 220.0);
        check("closing", after_a_closing(), 25, 480.0, 220.0);
        check("fading-list", fading(with_list()), 17, 600.0, 200.0);
        check("fading-choices", fading(screen()), 17, 480.0, 200.0);
        check("jump", after_a_jump(), 60, 480.0, 200.0);
    }

    /// A window that keeps its state from screen to screen.
    struct Window {
        cache: Option<Cache>,
        renderer: iced::Renderer,
        start: Instant,
    }

    impl Window {
        fn new() -> Self {
            let renderer = iced::Renderer::new(FONT, Pixels(SIZE), Some("tiny-skia"));
            let renderer = iced::futures::executor::block_on(renderer).unwrap();
            Self { cache: Some(Cache::default()), renderer, start: Instant::now() }
        }

        /// Shows a screen some milliseconds after the start, and says when the next frame comes.
        fn frame(&mut self, screen: &Screen, time: u64) -> Option<Duration> {
            self.show(screen, time).0
        }

        /// Shows a screen, and also says what the input method gets to know.
        fn show(&mut self, screen: &Screen, time: u64) -> (Option<Duration>, InputMethod) {
            let now = self.start + Duration::from_millis(time);
            let state = self.send(screen, Event::Window(window::Event::RedrawRequested(now)));
            let user_interface::State::Updated { redraw_request, input_method, .. } = state else {
                panic!()
            };
            let next = match redraw_request {
                window::RedrawRequest::At(next) => Some(next - now),
                window::RedrawRequest::NextFrame => Some(Duration::ZERO),
                window::RedrawRequest::Wait => None,
            };
            (next, input_method)
        }

        fn send(&mut self, screen: &Screen, event: Event) -> user_interface::State {
            self.send_to(screen, Size::new(480.0, 200.0), mouse::Cursor::Unavailable, event)
        }

        /// Returns the shape of the mouse at a point.
        fn shape(&mut self, screen: &Screen, size: Size, at: Point) -> mouse::Interaction {
            let event = Event::Mouse(mouse::Event::CursorMoved { position: at });
            let state = self.send_to(screen, size, mouse::Cursor::Available(at), event);
            let user_interface::State::Updated { mouse_interaction, .. } = state else { panic!() };
            mouse_interaction
        }

        fn send_to(
            &mut self,
            screen: &Screen,
            size: Size,
            cursor: mouse::Cursor,
            event: Event,
        ) -> user_interface::State {
            let cache = self.cache.take().unwrap();
            let page = Element::from(Page::new(screen, DARK, 2.0));
            let mut window = UserInterface::build(page, size, cache, &mut self.renderer);
            let (state, _) = window.update(
                &[event],
                cursor,
                &mut self.renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Vec::new(),
            );
            self.cache = Some(window.into_cache());
            state
        }
    }

    #[test]
    fn frames_follow_only_while_something_moves() {
        let mut window = Window::new();
        let [old, new] = after_a_scroll();
        assert_eq!(window.frame(&old, 0), None);
        assert_eq!(window.frame(&new, 500), Some(FRAME));
        assert_eq!(window.frame(&new, 600), Some(FRAME));
        assert_eq!(window.frame(&new, 612), None);
        assert_eq!(window.frame(&new, 900), None);
        let again = Moves { text: Some(2), ..Moves::default() };
        assert_eq!(window.frame(&Screen { moves: again, ..old.clone() }, 950), Some(FRAME));
        assert_eq!(window.frame(&Screen { moves: Moves::default(), ..old }, 960), None);
    }

    #[test]
    fn keys_are_reported() {
        let screen = screen();
        let mut window = simulator(&screen, DARK, Size::new(480.0, 200.0));
        window.tap_key(Named::Enter);
        window.typewrite("a");
        let inputs: Vec<_> = window.into_messages().collect();
        assert_eq!(inputs, [Input::Key("RET".parse().unwrap()), Input::Key(Key::character('a'))]);
    }

    /// What a window with two pixels of the screen for each of its own reports after some events.
    /// A press and a release of a button of the mouse.
    fn click(button: mouse::Button) -> [Event; 2] {
        [mouse::Event::ButtonPressed(button), mouse::Event::ButtonReleased(button)]
            .map(Event::Mouse)
    }

    fn reported(screen: &Screen, at: Point, events: impl IntoIterator<Item = Event>) -> Vec<Input> {
        let mut window = simulator(screen, DARK, Size::new(480.0, 200.0));
        window.point_at(at);
        window.simulate(events);
        window.into_messages().collect()
    }

    #[test]
    fn an_input_method_writes_at_the_cursor() {
        let place = |screen: &Screen| {
            let (_, method) = Window::new().show(screen, 0);
            let InputMethod::Enabled { cursor, purpose, .. } = method else { panic!("{method:?}") };
            (cursor.position(), purpose)
        };
        let advance = 8.4;
        let assert_at = |screen: &Screen, x: f32, y: f32, wanted: Purpose| {
            let (at, purpose) = place(screen);
            assert!((at.x - x).abs() < 1.0 && (at.y - y).abs() < 0.01, "{at:?} is not {x}, {y}");
            assert_eq!(purpose, wanted);
        };
        assert_at(&screen(), EDGE + 6.0 * advance, 200.0 - BAR + PLAIN.inset(), Purpose::Normal);
        let in_text = Screen { bottom_cursor: None, ..screen() };
        assert_at(&in_text, gutter(advance) + 8.0 * advance, LINE, Purpose::Normal);
        let wide = Screen { more_digits: 2, ..in_text };
        assert_at(&wide, gutter(advance) + 10.0 * advance, LINE, Purpose::Normal);
        let top = 200.0 - 2.0 * BAR - 3.0 * LINE;
        assert_at(&with_terminal(), EDGE, top + 2.0 * LINE, Purpose::Terminal);
    }

    #[test]
    fn a_click_counts_the_cells_after_wide_line_numbers() {
        let screen = Screen { bottom_cursor: None, more_digits: 2, ..screen() };
        let press = |cell: f32| {
            let at = Point::new(gutter(8.4) + cell * 8.4 + 1.0, 1.5 * LINE);
            let inputs = reported(&screen, at, click(mouse::Button::Left));
            let Some(Input::Click { row, cell, .. }) = inputs.first() else { panic!("{inputs:?}") };
            (*row, *cell)
        };
        assert_eq!([press(1.0), press(2.0), press(5.0)], [(1, 0), (1, 0), (1, 3)]);
    }

    #[test]
    fn a_letter_of_a_command_does_not_go_to_an_input_method() {
        let screen = Screen { wants_key: true, ..screen() };
        assert_eq!(Window::new().show(&screen, 0).1, InputMethod::Disabled);
    }

    #[test]
    fn a_click_on_the_keys_that_can_follow_does_nothing() {
        let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let click = |screen: &Screen, y| reported(screen, Point::new(40.0, y), [click.clone()]);
        let bottom = 200.0 - BAR;
        let [file, terminal] = [screen(), with_terminal()].map(with_guide);
        // The list has the 3 rows above the minibuffer.
        for y in [bottom - 1.0, bottom - 2.5 * LINE] {
            assert_eq!((click(&file, y), click(&terminal, y)), (Vec::new(), Vec::new()), "{y}");
        }
        let mode = bottom - 3.0 * LINE - 1.0;
        assert_eq!(click(&terminal, mode), [Input::ClickPane(None)]);
        assert_eq!(click(&screen(), bottom - BAR - 2.5 * LINE).len(), 1);
    }

    #[test]
    fn an_input_method_types_what_it_commits() {
        let preedit = input_method::Event::Preedit("ni".into(), None);
        let commit = input_method::Event::Commit("\u{4f60}\u{597d}\n".into());
        let events = [preedit, commit].map(Event::InputMethod);
        let inputs = reported(&screen(), Point::ORIGIN, events);
        assert_eq!(inputs, ['\u{4f60}', '\u{597d}'].map(|sign| Input::Key(Key::character(sign))));
    }

    #[test]
    fn a_selection_ends_with_the_button_and_a_middle_click_pastes() {
        let button = |button| Event::Mouse(mouse::Event::ButtonPressed(button));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let (left, middle) = (button(mouse::Button::Left), button(mouse::Button::Middle));
        let text = Point::new(0.0, 30.0);
        let inputs = reported(&screen(), text, [left, release.clone(), release]);
        assert_eq!(inputs, [Input::Click { row: 1, cell: 0, extend: false }, Input::Release]);

        let place = Input::ClickMiddle(Some((1, 0)));
        assert_eq!(reported(&screen(), text, [middle.clone()]), [place]);
        let below = |screen: &Screen, y| reported(screen, Point::new(0.0, y), [middle.clone()]);
        assert_eq!(below(&with_terminal(), 120.0), [Input::ClickMiddle(None)]);
        // The last line takes a paste only as a prompt.
        assert_eq!(below(&screen(), 190.0), [Input::ClickMiddle(None)]);
        assert_eq!(below(&with_terminal(), 190.0), []);
    }

    #[test]
    fn the_cells_of_a_listing_start_at_the_edge() {
        let click = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let at = Point::new(EDGE, 30.0);
        let inputs =
            |screen: &Screen, x: f32| reported(screen, Point::new(at.x + x, at.y), [click.clone()]);
        let cell = |cell| [Input::Click { row: 1, cell, extend: false }];
        assert_eq!(inputs(&with_listing(), 0.0), cell(0));
        assert_ne!(inputs(&with_listing(), 60.0), cell(0));
        assert_eq!(inputs(&screen(), 60.0), cell(0));
    }

    #[test]
    fn a_click_into_the_pane_has_its_row_and_cell() {
        let left = mouse::Button::Left;
        let click = |x, y| reported(&with_terminal(), Point::new(x, y), click(left));
        let top = 200.0 - 2.0 * BAR - 3.0 * LINE;
        assert_eq!(click(EDGE + 8.4 * 4.5, top + 1.5 * LINE), [Input::ClickPane(Some((1, 4)))]);
        assert_eq!(click(EDGE, top), [Input::ClickPane(Some((0, 0)))]);
        assert_eq!(click(EDGE, top + 3.0 * LINE - 1.0), [Input::ClickPane(Some((2, 0)))]);
    }

    #[test]
    fn a_click_on_a_mode_line_belongs_to_the_pane_above_it() {
        let click =
            |screen: &Screen, y, button| reported(screen, Point::new(EDGE, y), click(button));
        let (left, middle) = (mouse::Button::Left, mouse::Button::Middle);
        let end = 200.0 - 2.0 * BAR;
        let file_end = end - 3.0 * LINE - BAR;
        let split = with_terminal();
        let in_file = click(&split, file_end - 1.0, left);
        assert!(matches!(in_file[..], [Input::Click { .. }, Input::Release]));
        for y in [file_end + 1.0, file_end + BAR - 1.0] {
            assert_eq!(click(&split, y, left), [Input::ClickMode]);
            assert_eq!(click(&split, y, middle), []);
        }
        for y in [end, end + BAR - 1.0] {
            assert_eq!(click(&split, y, left), [Input::ClickPane(None)]);
        }
        assert_eq!(click(&split, end + BAR, left), []);
        // Without a pane, the file always has the keyboard focus.
        assert_eq!(click(&with_list(), end + 1.0, left), []);
    }

    /// The inputs of events in a window with three files.
    fn in_files(events: impl IntoIterator<Item = (Point, Event)>) -> Vec<Input> {
        let screen = with_files();
        let mut window = simulator(&screen, DARK, FILES);
        for (at, event) in events {
            window.point_at(at);
            window.simulate([event]);
        }
        window.into_messages().collect()
    }

    const FILES: Size = Size::new(760.0, 330.0);
    /// The left edges of the panes on the right, and the lower end of the upper one.
    const RIGHT: f32 = 760.0 - 2.0 * EDGE - 37.0 * 8.4;
    const LOWER: f32 = 330.0 - 2.0 * BAR - 5.0 * LINE;

    #[test]
    fn a_click_in_another_pane_moves_the_focus_first() {
        let press =
            |x, y| in_files(click(mouse::Button::Left).map(|event| (Point::new(x, y), event)));
        let place = |row, cell| Input::Click { row, cell, extend: false };
        let other = |pane, input| Input::In(pane, Box::new(input));
        let start = gutter(8.4);
        assert_eq!(press(start, 30.0), [other(0, place(1, 0)), Input::Release]);
        assert_eq!(press(RIGHT + start + 9.0, 30.0), [place(1, 1), Input::Release]);
        assert_eq!(press(RIGHT + EDGE, LOWER + 30.0), [other(2, place(1, 0)), Input::Release]);
        let end = 330.0 - BAR;
        assert_eq!(press(20.0, end - 1.0), [other(0, Input::ClickMode)]);
        assert_eq!(press(RIGHT + 20.0, end - 1.0), [other(2, Input::ClickMode)]);
        assert_eq!(press(RIGHT + 20.0, LOWER - BAR + 1.0), [Input::ClickMode]);
        assert_eq!(press(RIGHT + 20.0, end + 1.0), []);
        let at = Point::new(start, 30.0);
        let middle = in_files([(at, click(mouse::Button::Middle)[0].clone())]);
        assert_eq!(middle, [other(0, Input::ClickMiddle(Some((1, 0))))]);
    }

    #[test]
    fn the_wheel_scrolls_a_pane_without_the_focus() {
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
        let wheel = |x, y| {
            let event = Event::Mouse(mouse::Event::WheelScrolled { delta });
            in_files([(Point::new(x, y), event)])
        };
        assert_eq!(wheel(40.0, 40.0), [Input::WheelIn(0, 3)]);
        assert_eq!(wheel(RIGHT + 40.0, 40.0), [Input::Wheel(3)]);
        assert_eq!(wheel(RIGHT + 40.0, LOWER + 5.0), [Input::WheelIn(2, 3)]);
    }

    #[test]
    fn the_mouse_moves_the_border_of_a_pane() {
        let [press, release] = click(mouse::Button::Left);
        let drag = |from: Point, to: Vector| {
            let steps = [Vector::ZERO, to * 0.01, to, to];
            let moved = steps.map(|step| {
                let position = from + step;
                (position, Event::Mouse(mouse::Event::CursorMoved { position }))
            });
            let ends = [(from, press.clone())].into_iter().chain(moved);
            in_files(ends.chain([(from + to, release.clone())]))
        };
        let border = |split, second, of| Input::MoveBorder { split, second, of };
        let beside = Point::new(RIGHT - 1.0, 100.0);
        assert_eq!(drag(beside, Vector::new(-84.0, 0.0)), [border(0, 47, 84)]);
        assert_eq!(drag(beside, Vector::new(84.0, 0.0)), [border(0, 27, 84)]);
        assert_eq!(drag(beside, Vector::new(320.0, 0.0)), [border(0, 0, 84)]);
        let below = Point::new(RIGHT + 60.0, LOWER);
        assert_eq!(drag(below, Vector::new(0.0, -2.0 * LINE)), [border(1, 7, 12)]);
        assert_eq!(drag(below, Vector::new(0.0, -LOWER)), [border(1, 12, 12)]);
        // A selection in a pane does not move a border.
        let text = drag(Point::new(RIGHT + 60.0, 50.0), Vector::new(-90.0, 0.0));
        assert!(text.iter().all(|input| matches!(input, Input::Click { .. } | Input::Release)));
    }

    #[test]
    fn the_shape_of_the_mouse_shows_a_border() {
        let screen = with_files();
        let mut window = Window::new();
        let mut shape = |x, y| window.shape(&screen, FILES, Point::new(x, y));
        assert_eq!(shape(RIGHT, 100.0), mouse::Interaction::ResizingHorizontally);
        assert_eq!(shape(RIGHT + 60.0, LOWER), mouse::Interaction::ResizingVertically);
        assert_eq!(shape(RIGHT + 60.0, 50.0), mouse::Interaction::None);
    }

    #[test]
    fn the_panes_fill_the_window_without_an_overlap() {
        let [round, _] = &adwaita();
        let [bevel, _] = &bevel();
        for look in [DARK, round, bevel] {
            for size in [FILES, Size::new(1023.5, 611.25), Size::new(90.0, 60.0)] {
                let screen = with_files_and_terminal();
                let page = Page::new(&screen, look, 2.0);
                let gap = look.space.gap;
                for hidden in [0.0, page.open_height()] {
                    let Areas { panes, borders, bottom } = page.areas(size, 8.4, hidden);
                    let cards: Vec<_> = panes.iter().map(PaneArea::card).collect();
                    assert_eq!((cards.len(), borders.len()), (4, 3));
                    for (index, card) in cards.iter().enumerate() {
                        let others = cards[..index].iter();
                        let overlap = |other: &Rectangle| {
                            let common = card.intersection(other);
                            common.is_some_and(|common| common.width.min(common.height) > 0.01)
                        };
                        assert!(
                            size == Size::new(90.0, 60.0)
                                || !others.copied().any(|own| overlap(&own))
                        );
                    }
                    let last = cards.iter().map(|card| card.x + card.width).fold(0.0, f32::max);
                    assert!((last - (size.width - gap)).abs() < 0.01);
                    assert!((bottom.y + bottom.height - (size.height - gap)).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn a_click_on_the_list_does_not_reach_the_text_behind_it() {
        let left = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let click = |cell: f32, y| {
            let at = Point::new(gutter(8.4) + cell * 8.4, y);
            reported(&with_list(), at, [left.clone(), release.clone()])
        };
        // The list has 4 rows from the row 2, and starts at the cell 11.
        for (y, row) in [(2.0 * LINE, 0), (3.0 * LINE - 1.0, 0), (5.5 * LINE, 3)] {
            assert_eq!(click(11.0, y), [Input::ClickList(row)]);
        }
        let in_text = |row, cell| [Input::Click { row, cell, extend: false }, Input::Release];
        assert_eq!(click(11.0, 1.5 * LINE), in_text(1, 11));
        assert_eq!(click(11.0, 6.5 * LINE), in_text(6, 11));
        assert_eq!(click(10.0, 3.5 * LINE), in_text(3, 10));
    }

    #[test]
    fn a_selection_in_a_document_of_the_pane_stays_in_it() {
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let move_to = |position| Event::Mouse(mouse::Event::CursorMoved { position });
        let screen = with_documentation();
        let top = 200.0 - 2.0 * BAR - 3.0 * LINE;
        let at = |cell: f32, row: f32| Point::new(EDGE + 8.4 * cell, top + LINE * row);
        let mut window = simulator(&screen, DARK, Size::new(480.0, 200.0));
        for (point, event) in [
            (at(4.4, 1.5), press.clone()),
            (at(6.6, 2.5), move_to(at(6.6, 2.5))),
            (at(6.0, 3.5), move_to(at(6.0, 3.5))),
            (at(2.0, -4.0), move_to(at(2.0, -4.0))),
            (at(2.0, -4.0), release),
            (at(2.0, 0.5), move_to(at(2.0, 0.5))),
        ] {
            window.point_at(point);
            window.simulate([event]);
        }
        let select = |row, cell| Input::SelectInPane { row, cell };
        let expected = [
            Input::ClickPane(Some((1, 4))),
            select(2, 7),
            select(2, 6),
            select(0, 2),
            Input::Release,
        ];
        assert_eq!(window.into_messages().collect::<Vec<_>>(), expected);

        let shift = keyboard::Event::ModifiersChanged(keyboard::Modifiers::SHIFT);
        let events = [Event::Keyboard(shift), press.clone()];
        assert_eq!(reported(&screen, at(3.0, 0.5), events), [select(0, 3)]);
        // The completions of a prompt have no cursor.
        let click = [press, Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))];
        let click = reported(&with_completions(), at(4.4, 1.5), click);
        assert_eq!(click, [Input::ClickPane(Some((1, 4)))]);
    }

    #[test]
    fn a_touchpad_scrolls_as_far_as_the_fingers_go() {
        let scroll = |y| {
            let delta = mouse::ScrollDelta::Pixels { x: 0.0, y };
            Event::Mouse(mouse::Event::WheelScrolled { delta })
        };
        let events = [scroll(-3.0 * LINE), scroll(-LINE), scroll(2.0 * LINE)];
        let inputs = reported(&screen(), Point::new(100.0, 30.0), events);
        assert_eq!(inputs, [Input::Wheel(1), Input::Wheel(1), Input::Wheel(-1)]);
    }

    #[test]
    fn the_wheel_scrolls_the_pane_below_it() {
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 };
        let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
        let at = |screen: &Screen, y| reported(screen, Point::new(100.0, y), [wheel.clone()]);
        let below = 200.0 - 2.0 * BAR - LINE;
        for screen in [with_terminal(), with_documentation(), with_completions()] {
            assert_eq!(at(&screen, below), [Input::WheelInPane(-3)]);
            assert_eq!(at(&screen, 30.0), [Input::Wheel(-3)]);
        }
        let mut screen = with_terminal();
        screen.terminal.as_mut().unwrap().grid.scrollback = Scrollback::AlternateScreen;
        assert_eq!(at(&screen, below), [Input::Wheel(-3)]);
    }
}
