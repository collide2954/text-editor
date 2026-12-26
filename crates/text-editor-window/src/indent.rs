use text_editor_protocol::Language;
use text_editor_text::{Blocks, Change, Signs, Starts, indent_unit};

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
        let blocks = blocks(self.language.as_ref());
        let is_closing = matches!(character, '}' | ')' | ']')
            || character == '>' && matches!(blocks, Blocks::Tags(_));
        if is_closing && !self.is_listing() {
            let syntax = |place| self.colors.syntax(place);
            return self.document.insert_closing(character, blocks, syntax);
        }
        self.document.insert(character.encode_utf8(&mut [0; 4]))
    }

    /// Comments out the lines of the selections, or uncomments them. Returns `None` for a language
    /// without comments.
    pub fn toggle_comment(&mut self) -> Option<Change> {
        let language = self.language.as_ref()?;
        let start = language.comment.as_deref()?;
        let signs = Signs { start, end: language.comment_end.as_deref().unwrap_or_default() };
        let blocks = blocks(self.language.as_ref());
        Some(self.document.toggle_comment(signs, blocks, |place| self.colors.syntax(place)))
    }

    pub fn new_line(&mut self) -> Change {
        if self.plugin_view.is_some() {
            return self.document.insert("\n");
        }
        let (unit, blocks) = (self.indent_unit(), blocks(self.language.as_ref()));
        self.document.new_line(&unit, blocks, |place| self.colors.syntax(place))
    }

    /// Indents the lines of the selections by the brackets and the tags. Without them around the
    /// blocks, only the user knows the right indentation, so this adds one unit instead.
    pub fn indent(&mut self) -> Change {
        let (unit, blocks) = (self.indent_unit(), blocks(self.language.as_ref()));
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
        if blocks(self.language.as_ref()) != Blocks::Brackets {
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

fn blocks(language: Option<&Language>) -> Blocks<'_> {
    let Some(language) = language else { return Blocks::None };
    let brackets = language.tags.map_or(Blocks::Brackets, Blocks::Tags);
    language.block.map_or(brackets, |block| {
        Blocks::After(Starts { block, text: &language.block_text, item: language.item })
    })
}
