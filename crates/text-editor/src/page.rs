use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{Quad, Style};
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Shell, Text, Widget, mouse};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, color, keyboard,
    window,
};
use text_editor_window::{
    DocumentationPane, Hue, Key, Kind, ListPane, Screen, TerminalPane, cells,
};

use crate::keyboard::keys;

pub const FONT: Font = Font::with_name("Adwaita Mono");

const SIZE: f32 = 14.0;
const LINE: f32 = 20.0;
const BAR: f32 = 24.0;
const EDGE: f32 = 8.0;
const GUTTER_CELLS: usize = 6;
const CHOICES: usize = 8;

/// The grays of the window, and the colors that only code has.
#[derive(Clone, Copy, Debug)]
pub struct Grays {
    pub page: Color,
    pub text: Color,
    quiet: Color,
    line: Color,
    selection: Color,
    bar: Color,
    error: Color,
    warning: Color,
    keyword: Color,
    kind: Color,
    function: Color,
    string: Color,
    constant: Color,
    comment: Color,
}

/// The first colors of a terminal, for a dark and for a light page.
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

impl Grays {
    fn hue(&self, hue: Hue) -> Color {
        // The 6 steps of each part of the colors from 16 on.
        let step = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
        match hue {
            Hue::Text => self.text,
            Hue::Page => self.page,
            Hue::Rgb(red, green, blue) => Color::from_rgb8(red, green, blue),
            Hue::Index(index @ 0..16) => {
                let is_light = self.page.r > 0.5;
                HUES[usize::from(index % 8)][usize::from(is_light)]
            }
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

    const fn code(&self, kind: Option<Kind>) -> Color {
        match kind {
            None => self.text,
            Some(Kind::Keyword) => self.keyword,
            Some(Kind::Type) => self.kind,
            Some(Kind::Function) => self.function,
            Some(Kind::Text) => self.string,
            Some(Kind::Constant) => self.constant,
            Some(Kind::Comment | Kind::Attribute) => self.comment,
        }
    }
}

/// The grays are those of libadwaita 1.10: the view, its text, dim text, a line under the pointer and
/// the sidebar. The selection is its blue accent at 30%. The colors of code are not from there.
pub const DARK: Grays = Grays {
    page: color!(0x1d_1d_20),
    text: color!(0xff_ff_ff),
    quiet: color!(0x99_99_9b),
    line: color!(0x26_26_29),
    selection: color!(0x24_3c_5b),
    bar: color!(0x2e_2e32),
    error: color!(0xff_6b_5e),
    warning: color!(0xe5_a5_0a),
    keyword: color!(0xff_a3_48),
    kind: color!(0x99_c1_f1),
    function: color!(0x7f_d1_cf),
    string: color!(0x8f_f0_a4),
    constant: color!(0xdc_8a_dd),
    comment: color!(0x9a_99_96),
};

pub const LIGHT: Grays = Grays {
    page: color!(0xff_ff_ff),
    text: color!(0x33_33_38),
    quiet: color!(0x8f_8f_91),
    line: color!(0xf7_f7_f7),
    selection: color!(0xc2_da_f7),
    bar: color!(0xeb_eb_ed),
    error: color!(0xc0_1c_28),
    warning: color!(0x9c_6e_03),
    keyword: color!(0xa8_3c_00),
    kind: color!(0x1a_5f_b4),
    function: color!(0x0b_6e_75),
    string: color!(0x1c_70_33),
    constant: color!(0x81_3d_9c),
    comment: color!(0x6a_69_6e),
};

/// What the user does in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Click {
        row: usize,
        cell: usize,
        extend: bool,
    },
    Wheel(isize),
    WheelInPane(isize),
    /// A click into the pane below the file.
    EnterPane,
    /// The rows of the window, the cells of the file, and those of the full width.
    Size {
        rows: usize,
        cells: usize,
        width: usize,
    },
}

/// The one widget of the window. It draws a screen and reports what the user does.
#[derive(Debug)]
pub struct Page<'a> {
    screen: &'a Screen,
    grays: Grays,
}

impl<'a> Page<'a> {
    pub const fn new(screen: &'a Screen, grays: Grays) -> Self {
        Self { screen, grays }
    }

    /// The height of the pane below the file with its bar, and whether the keys go there.
    fn pane(&self) -> (f32, bool) {
        let terminal = self.screen.terminal.as_ref().map(|pane| (pane.height, pane.is_active));
        let documentation = self.screen.documentation.as_ref();
        let pane = terminal.or(documentation.map(|pane| (pane.height, pane.is_active)));
        pane.map_or((0.0, false), |(rows, is_active)| (float(rows) * LINE + BAR, is_active))
    }
}

#[derive(Default)]
struct State {
    advance: f32,
    size: (usize, usize),
    is_down: bool,
    shift: bool,
    wheel: f32,
}

impl State {
    fn cell_at(&self, at: Point) -> (usize, usize) {
        let cell = (at.x - gutter(self.advance)) / self.advance;
        (whole(at.y / LINE), whole(cell.round()))
    }
}

/// The space before the text of a line.
fn gutter(advance: f32) -> f32 {
    EDGE + float(GUTTER_CELLS + 1) * advance
}

fn float(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "it saturates")]
const fn whole(value: f32) -> usize {
    value as usize
}

fn words(content: String) -> Text<String, Font> {
    Text {
        content,
        bounds: Size::new(f32::INFINITY, LINE),
        size: Pixels(SIZE),
        line_height: text::LineHeight::Absolute(Pixels(LINE)),
        font: FONT,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    }
}

impl<Renderer: text::Renderer<Font = Font>> Widget<Input, Theme, Renderer> for Page<'_> {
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
            let ruler = words("0".repeat(100));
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
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                let rows = whole((bounds.height - 2.0 * BAR) / LINE).max(1);
                let cells =
                    whole((bounds.width - gutter(state.advance) - EDGE) / state.advance).max(1);
                if state.size != (rows, cells) {
                    state.size = (rows, cells);
                    let width = whole((bounds.width - 2.0 * EDGE) / state.advance).max(1);
                    shell.publish(Input::Size { rows, cells, width });
                }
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
                let Some(at) = cursor.position_in(bounds) else { return };
                let (row, cell) = state.cell_at(at);
                let (pane, _) = self.pane();
                if at.y > bounds.height - 2.0 * BAR - pane {
                    if pane > 0.0 && at.y < bounds.height - BAR {
                        shell.publish(Input::EnterPane);
                    }
                } else {
                    state.is_down = true;
                    shell.publish(Input::Click { row, cell, extend: state.shift });
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.is_down => {
                let Some(at) = cursor.position_in(bounds) else { return };
                let (row, cell) = state.cell_at(at);
                let row = row.min(state.size.0.saturating_sub(1));
                shell.publish(Input::Click { row, cell, extend: true });
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.is_down = false;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                state.wheel -= match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * 3.0,
                    mouse::ScrollDelta::Pixels { y, .. } => y / LINE,
                };
                let lines = whole(state.wheel.abs());
                if lines > 0 {
                    let is_up = state.wheel < 0.0;
                    state.wheel = state.wheel.fract();
                    let lines = isize::try_from(lines).unwrap_or(isize::MAX);
                    let lines = if is_up { -lines } else { lines };
                    let last = bounds.height - 2.0 * BAR - self.pane().0;
                    let is_below = cursor.position_in(bounds).is_some_and(|at| at.y > last);
                    shell.publish(match self.screen.documentation {
                        Some(_) if is_below => Input::WheelInPane(lines),
                        _ => Input::Wheel(lines),
                    });
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let advance = tree.state.downcast_ref::<State>().advance;
        let mut brush = Brush { renderer, bounds: layout.bounds(), advance };
        let (height, _) = self.pane();
        let bar = brush.bounds.height - 2.0 * BAR - height;
        self.draw_rows(&mut brush, bar);
        self.draw_list(&mut brush);
        self.draw_bar(&mut brush, bar);
        self.draw_pane(&mut brush, bar + BAR);
        self.draw_bottom(&mut brush);
    }
}

/// Draws at points of the window, whose letters are all as wide as the advance.
struct Brush<'a, Renderer> {
    renderer: &'a mut Renderer,
    bounds: Rectangle,
    advance: f32,
}

impl<Renderer: text::Renderer<Font = Font>> Brush<'_, Renderer> {
    fn fill(&mut self, x: f32, y: f32, width: f32, height: f32, color: Color) {
        let bounds = Rectangle { x: self.bounds.x + x, y: self.bounds.y + y, width, height };
        self.renderer.fill_quad(Quad { bounds, ..Quad::default() }, color);
    }

    fn write(&mut self, content: &str, x: f32, y: f32, color: Color) {
        let at = Point::new(self.bounds.x + x, self.bounds.y + y);
        self.renderer.fill_text(words(content.to_owned()), at, color, self.bounds);
    }

    /// Writes a text that ends at the right edge.
    fn write_right(&mut self, content: &str, y: f32, color: Color) {
        let width = float(content.chars().count()) * self.advance;
        self.write(content, self.bounds.width - EDGE - width, y, color);
    }
}

const INSET: f32 = (BAR - LINE) / 2.0;
/// The space around the text of the list.
const PAD: f32 = 6.0;

impl Page<'_> {
    fn draw_rows<Renderer>(&self, brush: &mut Brush<'_, Renderer>, end: f32)
    where
        Renderer: text::Renderer<Font = Font>,
    {
        let (grays, advance, gutter) = (self.grays, brush.advance, gutter(brush.advance));
        let (_, pane_is_active) = self.pane();
        let cursor_color = if pane_is_active { grays.quiet } else { grays.text };
        for (index, row) in self.screen.rows.iter().enumerate() {
            let y = float(index) * LINE;
            if y + LINE > end {
                break;
            }
            if row.is_current {
                brush.fill(0.0, y, brush.bounds.width, LINE, grays.line);
            }
            for range in &row.selected {
                let x = gutter + float(range.start) * advance;
                brush.fill(x, y, float(range.len()) * advance, LINE, grays.selection);
            }
            let number = format!("{:>GUTTER_CELLS$}", row.line);
            brush.write(&number, EDGE - advance, y, grays.quiet);
            for part in &row.parts {
                let x = gutter + float(part.cell) * advance;
                brush.write(&part.text, x, y, grays.code(part.kind));
            }
            for mark in &row.faults {
                let color = if mark.is_error { grays.error } else { grays.warning };
                let x = gutter + float(mark.cells.start) * advance;
                brush.fill(x, y + LINE - 2.0, float(mark.cells.len()) * advance, 2.0, color);
            }
            for cursor in &row.cursors {
                brush.fill(gutter + float(*cursor) * advance, y, 2.0, LINE, cursor_color);
            }
        }
    }

    /// Draws the names that can go on at the cursor, over the text.
    fn draw_list<Renderer>(&self, brush: &mut Brush<'_, Renderer>)
    where
        Renderer: text::Renderer<Font = Font>,
    {
        let Some(ListPane { row, cell, width, entries, chosen }) = &self.screen.list else {
            return;
        };
        let (grays, advance) = (self.grays, brush.advance);
        let text = gutter(advance) + float(*cell) * advance;
        let (x, y) = (text - PAD, float(*row) * LINE);
        let (width, height) = (float(*width) * advance + 2.0 * PAD, float(entries.len()) * LINE);
        let area = Rectangle { x: brush.bounds.x + x, y: brush.bounds.y + y, width, height };
        brush.renderer.start_layer(area);
        brush.fill(x, y, width, height, grays.quiet);
        brush.fill(x + 1.0, y + 1.0, width - 2.0, height - 2.0, grays.line);
        for (index, (label, detail)) in entries.iter().enumerate() {
            let y = y + float(index) * LINE;
            let is_chosen = index == *chosen;
            if is_chosen {
                brush.fill(x + 1.0, y + 1.0, width - 2.0, LINE - 2.0, grays.selection);
            }
            brush.write(label, text, y, grays.text);
            let detail_width = float(cells(detail)) * advance;
            let color = if is_chosen { grays.text } else { grays.quiet };
            brush.write(detail, x + width - PAD - detail_width, y, color);
        }
        brush.renderer.end_layer();
    }

    fn draw_bar<Renderer>(&self, brush: &mut Brush<'_, Renderer>, y: f32)
    where
        Renderer: text::Renderer<Font = Font>,
    {
        let (screen, grays) = (self.screen, self.grays);
        brush.fill(0.0, y, brush.bounds.width, BAR, grays.bar);
        let name = if screen.name.is_empty() { "No file" } else { &screen.name };
        let state_of_file = if screen.is_modified { "  not saved" } else { "" };
        brush.write(&format!("{name}{state_of_file}"), EDGE, y + INSET, grays.text);
        let errors = match screen.faults {
            0 => String::new(),
            1 => "1 error   ".into(),
            count => format!("{count} errors   "),
        };
        brush.write_right(&(errors + &screen.place), y + INSET, grays.text);
    }

    /// Draws the terminal or the documentation, and its bar.
    fn draw_pane<Renderer>(&self, brush: &mut Brush<'_, Renderer>, top: f32)
    where
        Renderer: text::Renderer<Font = Font>,
    {
        let (grays, advance) = (self.grays, brush.advance);
        let bar = brush.bounds.height - 2.0 * BAR;
        if let Some(DocumentationPane { lines, is_active, .. }) = &self.screen.documentation {
            for (row, line) in lines.iter().enumerate() {
                brush.write(line, EDGE, top + float(row) * LINE, grays.text);
            }
            brush.fill(0.0, bar, brush.bounds.width, BAR, grays.bar);
            brush.write("Documentation", EDGE, bar + INSET, grays.text);
            if *is_active {
                brush.write_right("q closes it", bar + INSET, grays.text);
            }
        } else if let Some(TerminalPane { grid, height, is_active }) = &self.screen.terminal {
            for (row, runs) in grid.rows.iter().take(*height).enumerate() {
                let y = top + float(row) * LINE;
                for run in runs {
                    let x = EDGE + f32::from(run.cell) * advance;
                    if run.back != Hue::Page {
                        let width = f32::from(run.width) * advance;
                        brush.fill(x, y, width, LINE, grays.hue(run.back));
                    }
                    brush.write(&run.text, x, y, grays.hue(run.fore));
                }
            }
            if let Some((row, cell)) = grid.cursor.filter(|(row, _)| usize::from(*row) < *height) {
                let (x, y) = (EDGE + f32::from(cell) * advance, top + f32::from(row) * LINE);
                let color = if *is_active { grays.text } else { grays.quiet };
                brush.fill(x, y, 2.0, LINE, color);
            }
            brush.fill(0.0, bar, brush.bounds.width, BAR, grays.bar);
            brush.write("Terminal", EDGE, bar + INSET, grays.text);
        }
    }

    fn draw_bottom<Renderer>(&self, brush: &mut Brush<'_, Renderer>)
    where
        Renderer: text::Renderer<Font = Font>,
    {
        let (screen, grays, advance) = (self.screen, self.grays, brush.advance);
        let choices = &screen.choices[..screen.choices.len().min(CHOICES)];
        let height = BAR + float(choices.len()) * LINE;
        let (width, top) = (brush.bounds.width, brush.bounds.height - height);
        // The commands cover the text and the bars above, so they need a layer of their own.
        brush.renderer.start_layer(Rectangle { y: brush.bounds.y + top, height, ..brush.bounds });
        brush.fill(0.0, top, width, height, grays.page);
        brush.write(&screen.bottom, EDGE, top + INSET, grays.text);
        if let Some(cursor) = screen.bottom_cursor {
            brush.fill(EDGE + float(cursor) * advance, top + INSET, 2.0, LINE, grays.text);
        }
        let longest = choices.iter().map(|(name, _)| name.chars().count()).max();
        let second = EDGE + float(longest.unwrap_or(0).max(22) + 2) * advance;
        for (index, (name, detail)) in choices.iter().enumerate() {
            let y = top + BAR + float(index) * LINE;
            if index == 0 {
                brush.fill(0.0, y, width, LINE, grays.line);
            }
            brush.write(name, EDGE, y, grays.text);
            brush.write(detail, second, y, grays.quiet);
        }
        brush.renderer.end_layer();
    }
}

impl<'a, Renderer> From<Page<'a>> for Element<'a, Input, Theme, Renderer>
where
    Renderer: text::Renderer<Font = Font> + 'a,
{
    fn from(page: Page<'a>) -> Self {
        Self::new(page)
    }
}

#[cfg(test)]
pub mod tests {
    use iced::Settings;
    use iced::keyboard::key::Named;
    use iced::theme::Palette;
    use iced_test::Simulator;
    use text_editor_window::{Grid, Mark, Part, Row, Run};

    use super::*;

    fn screen() -> Screen {
        let part = |cell, text: &str, kind| Part { cell, text: text.into(), kind };
        let row = |line, parts: &[Part]| Row {
            line,
            parts: parts.to_vec(),
            cursors: Vec::new(),
            selected: Vec::new(),
            faults: Vec::new(),
            is_current: false,
        };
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
        rows[0].selected.push(3..7);
        rows[1].is_current = true;
        rows[1].cursors = vec![8];
        Screen {
            rows,
            name: "main.rs".into(),
            is_modified: true,
            place: "10:9".into(),
            faults: 1,
            terminal: None,
            documentation: None,
            list: None,
            bottom: "Command: sa".into(),
            bottom_cursor: Some(11),
            choices: vec![("save".into(), "C-x C-s".into())],
        }
    }

    /// A theme with the page behind the text, which the real window takes from its style.
    pub fn theme(grays: Grays) -> Theme {
        let palette = Palette { background: grays.page, ..Palette::DARK };
        Theme::custom("Page", palette)
    }

    pub fn simulator(screen: &Screen, grays: Grays, size: Size) -> Simulator<'_, Input> {
        let settings = Settings {
            fonts: crate::FONTS.map(Into::into).to_vec(),
            default_font: FONT,
            ..Settings::default()
        };
        Simulator::with_size(settings, size, Page::new(screen, grays))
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
        let terminal = TerminalPane { grid, height: 3, is_active: true };
        Screen {
            terminal: Some(terminal),
            bottom: String::new(),
            bottom_cursor: None,
            choices: Vec::new(),
            ..screen()
        }
    }

    fn with_documentation() -> Screen {
        let lines = ["fn main()", "", "Starts the program."].map(str::to_owned).to_vec();
        let documentation = DocumentationPane { lines, height: 3, is_active: true };
        Screen { documentation: Some(documentation), terminal: None, ..with_terminal() }
    }

    /// A line with a name, and the names that can go on below it.
    fn with_list() -> Screen {
        let part = |cell, text: &str, kind| Part { cell, text: text.into(), kind };
        let mut screen = with_documentation();
        screen.documentation = None;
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
        let list = ListPane { row: 2, cell: 11, width: 46, entries: entries.to_vec(), chosen: 1 };
        Screen { list: Some(list), ..screen }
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

    #[test]
    fn the_window_looks_as_it_did() {
        for (name, screen, width, height) in [
            ("commands", screen(), 480.0, 200.0),
            ("terminal", with_terminal(), 480.0, 220.0),
            ("documentation", with_documentation(), 480.0, 220.0),
            ("list", with_list(), 600.0, 200.0),
            ("place", with_place(), 600.0, 200.0),
        ] {
            for (tone, grays) in [("dark", DARK), ("light", LIGHT)] {
                let mut window = simulator(&screen, grays, Size::new(width, height));
                let picture = window.snapshot(&theme(grays)).unwrap();
                let file = format!("{}/tests/{name}-{tone}.png", env!("CARGO_MANIFEST_DIR"));
                if let Ok(folder) = std::env::var("TEXT_EDITOR_PICTURES") {
                    picture.matches_image(format!("{folder}/{name}-{tone}.png")).unwrap();
                }
                assert!(picture.matches_image(file).unwrap(), "{name} {tone}");
            }
        }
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
}
