use text_editor_text::{Blocks, Change, Signs, indent_unit};

use crate::file::File;

/// The indentation unit if neither the file nor its plugin defines one.
const UNIT: &str = "    ";

impl File {
    pub fn indent_unit(&self) -> String {
        let plugin = || self.language.as_ref()?.indent.clone();
        indent_unit(self.document.text()).or_else(plugin).unwrap_or_else(|| UNIT.into())
    }

    /// Types a character. A closing bracket or the end of a tag at the start of a line also indents
    /// the line.
    pub fn type_character(&mut self, character: char) -> Change {
        let blocks = self.blocks();
        let is_closing = matches!(character, '}' | ')' | ']')
            || character == '>' && matches!(blocks, Blocks::Tags(_));
        if is_closing && !self.is_listing() {
            let syntax = |place| self.colors.syntax(place);
            return self.document.insert_closing(character, blocks, syntax);
        }
        self.document.insert(character.encode_utf8(&mut [0; 4]))
    }

    fn blocks(&self) -> Blocks {
        let Some(language) = &self.language else { return Blocks::None };
        let brackets = language.tags.map_or(Blocks::Brackets, Blocks::Tags);
        language.block.map_or(brackets, Blocks::After)
    }

    /// Comments out the lines of the selections, or uncomments them. Returns `None` for a language
    /// without comments.
    pub fn toggle_comment(&mut self) -> Option<Change> {
        let language = self.language.as_ref()?;
        let start = language.comment.as_deref()?;
        let signs = Signs { start, end: language.comment_end.as_deref().unwrap_or_default() };
        let blocks = self.blocks();
        Some(self.document.toggle_comment(signs, blocks, |place| self.colors.syntax(place)))
    }

    pub fn new_line(&mut self) -> Change {
        if self.plugin_view.is_some() {
            return self.document.insert("\n");
        }
        let (unit, blocks) = (self.indent_unit(), self.blocks());
        self.document.new_line(&unit, blocks, |place| self.colors.syntax(place))
    }

    /// Indents the lines of the selections by the brackets and the tags. Without them around the
    /// blocks, only the user knows the right indentation, so this adds one unit instead.
    pub fn indent(&mut self) -> Change {
        let (unit, blocks) = (self.indent_unit(), self.blocks());
        if matches!(blocks, Blocks::None | Blocks::After(_)) {
            return self.document.add_indent(&unit);
        }
        self.document.indent(&unit, blocks, |place| self.colors.syntax(place))
    }

    /// Inserts one indentation unit before each selected line.
    pub fn add_indent(&mut self, times: usize) -> Change {
        let unit = self.indent_unit().repeat(times);
        self.document.add_indent(&unit)
    }

    /// Indents the selected lines by the brackets of the code. In a language without them, only the
    /// user knows the right indentation.
    pub fn reindent(&mut self) -> Change {
        if self.blocks() != Blocks::Brackets {
            return Change::default();
        }
        self.indent()
    }

    /// Removes indentation units from the lines of the selections.
    pub fn outdent(&mut self, times: usize) -> Change {
        let unit = self.indent_unit().repeat(times);
        self.document.remove_indent(&unit)
    }
}
