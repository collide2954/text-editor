use text_editor_text::{Blocks, Change, indent_unit};

use crate::file::File;

/// The indentation unit if neither the file nor its plugin defines one.
const UNIT: &str = "    ";

impl File {
    fn indent_unit(&self) -> String {
        let plugin = || self.language.as_ref()?.indent.clone();
        indent_unit(self.document.text()).or_else(plugin).unwrap_or_else(|| UNIT.into())
    }

    /// Types a character. A closing bracket at the start of a line also indents the line.
    pub fn type_character(&mut self, character: char) -> Change {
        if matches!(character, '}' | ')' | ']') && !self.is_listing() {
            return self.document.insert_closing(character, |place| self.colors.syntax(place));
        }
        self.document.insert(character.encode_utf8(&mut [0; 4]))
    }

    fn blocks(&self) -> Blocks {
        let Some(language) = &self.language else { return Blocks::None };
        language.block.map_or(Blocks::Brackets, Blocks::After)
    }

    pub fn new_line(&mut self) -> Change {
        if self.plugin_view.is_some() {
            return self.document.insert("\n");
        }
        let (unit, blocks) = (self.indent_unit(), self.blocks());
        self.document.new_line(&unit, blocks, |place| self.colors.syntax(place))
    }

    /// Indents the lines of the selections by the brackets of the code. Without brackets around the
    /// blocks, only the user knows the right indentation, so this adds one unit instead.
    pub fn indent(&mut self) -> Change {
        let unit = self.indent_unit();
        if self.blocks() != Blocks::Brackets {
            return self.document.add_indent(&unit);
        }
        self.document.indent(&unit, |place| self.colors.syntax(place))
    }

    /// Removes one indentation unit from the lines of the selections.
    pub fn outdent(&mut self) -> Change {
        let unit = self.indent_unit();
        self.document.remove_indent(&unit)
    }
}
