//! The buttons of plugins after the lines of a file.

use iced::{Point, Rectangle};
use text_editor_interface::ButtonIcon;
use text_editor_window::RowButton;

use super::{Brush, Draw, ICONS, Page, Sheet, float, row_start, whole};

/// The space above and below a button in its row.
const INSET: f32 = 1.0;

/// The use of a button by the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Touch {
    #[default]
    None,
    /// The mouse is over the button.
    Over,
    /// The left button of the mouse is pressed on it.
    Held,
}

impl Touch {
    /// Returns the opacity of the text color in the background. The buttons of libadwaita are the model,
    /// but are stronger. Then the colors of the icons would be hard to see.
    pub(super) const fn tint(self) -> f32 {
        match self {
            Self::None => 0.07,
            Self::Over => 0.12,
            Self::Held => 0.17,
        }
    }
}

/// Returns the character of an icon in [`ICONS`].
const fn glyph(icon: ButtonIcon) -> &'static str {
    match icon {
        ButtonIcon::Start => "\u{e005}",
        ButtonIcon::Stop => "\u{e006}",
    }
}

impl Page<'_> {
    /// Returns the area of a button in a row at `y`, relative to the file.
    pub(super) fn button_area(
        &self,
        sheet: Sheet<'_>,
        button: &RowButton,
        advance: f32,
        y: f32,
    ) -> Rectangle {
        Rectangle {
            x: row_start(sheet.is_listing, advance) + float(button.cell) * advance,
            y: y + INSET,
            width: float(button.cells()) * advance,
            height: self.look.space.line - 2.0 * INSET,
        }
    }

    /// Returns the visible row with the button at a point of the file. The label of a state is not a
    /// button for the mouse.
    pub(super) fn button_at(&self, sheet: Sheet<'_>, advance: f32, at: Point) -> Option<usize> {
        let line = self.look.space.line;
        let index = whole(at.y / line);
        let button = sheet.rows.get(index)?.button.as_ref()?;
        let area = self.button_area(sheet, button, advance, float(index) * line);
        (button.command.is_some() && area.contains(at)).then_some(index)
    }

    /// Draws a button. While labels cover the text, it is as gray as the text.
    pub(super) fn draw_button<Renderer: Draw>(
        &self,
        brush: &mut Brush<'_, Renderer>,
        button: &RowButton,
        area: Rectangle,
        touch: Touch,
        is_dimmed: bool,
    ) {
        let (grays, advance) = (&self.look.grays, brush.advance);
        let (text, y) = (area.x + advance, area.y - INSET);
        if button.command.is_none() || is_dimmed {
            let label = text + if button.icon.is_some() { 2.0 * advance } else { 0.0 };
            brush.write(&button.label, label, y, grays.quiet);
            return;
        }
        brush.fill_round(area, self.look.space.round / 2.0, grays.text.scale_alpha(touch.tint()));
        brush.draw_edge(area, touch != Touch::Held);
        let mut label = text;
        if let Some(icon) = button.icon {
            let color = match icon {
                ButtonIcon::Start => grays.string,
                ButtonIcon::Stop => grays.error,
            };
            // The lines of an icon are sharp only at a whole pixel.
            brush.write_in(ICONS, glyph(icon), (text - 2.0).round(), y, color);
            label += 2.0 * advance;
        }
        brush.write(&button.label, label, y, grays.text);
    }
}
