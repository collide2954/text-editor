use text_editor_text::{Change, indent_unit};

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
        if matches!(character, '}' | ')' | ']') && self.listing.is_none() {
            return self.document.insert_closing(character, |place| self.colors.syntax(place));
        }
        self.document.insert(character.encode_utf8(&mut [0; 4]))
    }

    pub fn new_line(&mut self) -> Change {
        let unit = self.indent_unit();
        let is_code = self.language.is_some();
        self.document.new_line(&unit, is_code, |place| self.colors.syntax(place))
    }

    /// Indents the lines of the selections. A file without a language is not code, so this adds one
    /// unit instead.
    pub fn indent(&mut self) -> Change {
        let unit = self.indent_unit();
        if self.language.is_none() {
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
