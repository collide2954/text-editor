macro_rules! commands {
    ($($command:ident $name:literal $help:literal)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Command {
            $($command,)*
        }

        impl Command {
            pub const ALL: &[Self] = &[$(Self::$command,)*];

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$command => $name,)*
                }
            }

            pub const fn help(self) -> &'static str {
                match self {
                    $(Self::$command => $help,)*
                }
            }
        }
    };
}

commands! {
    OpenFile "open-file" "Opens a file by its path."
    Dired "dired" "Lists a folder, in which keys open, mark, copy and rename files."
    DiredJump "dired-jump" "Lists the folder of the file, with the cursor on the file."
    SwitchFile "switch-file" "Goes to another open file or pane by its name."
    CloseFile "close-file" "Closes the file or the pane with the cursor."
    Save "save" "Writes the file to the disk, in its usual form if its language has one."
    SaveAll "save-all" "Writes each changed file to the disk."
    Quit "quit" "Closes the editor. It asks first when a change is not saved."
    RunCommand "run-command" "Runs a command by its name."
    Cancel "cancel" "Drops the prompt, the chord, the list, the selection and the added cursors."
    Left "left" "Moves one character to the left."
    Right "right" "Moves one character to the right."
    Up "up" "Moves one line up."
    Down "down" "Moves one line down."
    WordLeft "word-left" "Moves to the start of the word."
    WordRight "word-right" "Moves to the end of the word."
    StartOfLine "start-of-line" "Moves to the first letter of the line, and then to its edge."
    EndOfLine "end-of-line" "Moves to the end of the line."
    PageUp "page-up" "Moves up by one screen."
    PageDown "page-down" "Moves down by one screen."
    StartOfFile "start-of-file" "Moves to the start of the file."
    EndOfFile "end-of-file" "Moves to the end of the file."
    Define "go-to-definition" "Goes to the definition of the name at the cursor."
    GoBack "go-back" "Goes back to the place before the last jump to a definition."
    Describe "describe-name" "Shows the documentation of the name at the cursor. q closes it."
    Rename "rename-name" "Gives the name at the cursor another one in every file, without a save."
    NextFault "next-error" "Moves to the next error or warning."
    Commit "git-commit" "Makes a commit of all that is staged."
    StageFile "git-stage" "Adds the saved file to the next commit."
    OpenTerminal "open-terminal" "Opens a shell below the file, or goes to it."
    OtherPane "other-pane" "Goes from the file to the pane below it and back."
    Accept "answer-yes" "Says yes to the question in the bottom line."
    Refuse "answer-no" "Says no to the question in the bottom line, until the editor ends."
    InstallPlugin "install-plugin" "Downloads a plugin from GitHub by its name."
    UpdatePlugins "update-plugins" "Asks GitHub for new versions of the plugins, and you about each one."
    RestorePlugin "restore-plugin" "Goes back to the version of a plugin before its last update."
    SetMark "set-mark" "Starts a selection that each movement extends."
    SelectAll "select-all" "Selects the full text."
    CursorAbove "cursor-above" "Adds a cursor on the line above."
    CursorBelow "cursor-below" "Adds a cursor on the line below."
    Cut "cut" "Moves the selection, or else the line, to the clipboard."
    Copy "copy" "Copies the selection, or else the line, to the clipboard."
    Paste "paste" "Puts the clipboard into the text."
    CutToEndOfLine "cut-to-end-of-line" "Moves the rest of the line to the clipboard."
    DeleteLeft "delete-left" "Deletes the selection or the character before the cursor."
    DeleteRight "delete-right" "Deletes the selection or the character after the cursor."
    DeleteWordLeft "delete-word-left" "Deletes to the start of the word."
    DeleteWordRight "delete-word-right" "Deletes to the end of the word."
    NewLine "new-line" "Starts a new line."
    Indent "indent" "Takes the marked entry of the list, goes to the next argument place, or types four spaces."
    Undo "undo" "Takes the last step back."
    Redo "redo" "Does the step again that was taken back."
    Telegram "telegram" "Lists the chats of Telegram."
    TelegramOpen "telegram-open" "Opens the chat at the cursor."
    TelegramSend "telegram-send" "Sends the text at the end of the chat."
    TelegramQuit "telegram-quit" "Leaves the list of chats for the last file."
    TelegramSignOut "telegram-sign-out" "Ends the session at Telegram and deletes its key from this computer."
    DiredOpen "dired-open" "Opens the file or the folder at the cursor."
    DiredUp "dired-up" "Lists the folder above, with the cursor on this one."
    DiredUnfold "dired-unfold" "Opens the folder at the cursor in place, or closes it."
    DiredRefresh "dired-refresh" "Reads the folder again."
    DiredSort "dired-sort" "Sorts by name, by date or by size, in turn."
    DiredDetails "dired-details" "Shows the full line of ls -l, or the short one."
    DiredHideIgnored "dired-hide-ignored" "Hides what Git ignores, or shows it."
    DiredQuit "dired-quit" "Leaves the listing for the last file."
    DiredPreview "dired-preview" "Shows the file at the cursor in the other pane, or stops that."
    DiredMark "dired-mark" "Marks the file at the cursor, or each selected one."
    DiredUnmark "dired-unmark" "Removes the mark of the file at the cursor, or of each selected one."
    DiredUnmarkBackward "dired-unmark-backward" "Goes to the file above and removes its mark."
    DiredUnmarkAll "dired-unmark-all" "Removes all marks."
    DiredToggleMarks "dired-toggle-marks" "Marks what has no mark, and removes the other marks."
    DiredMarkFolders "dired-mark-folders" "Marks all folders."
    DiredFlag "dired-flag-deletion" "Gives the file at the cursor the mark D, for dired-delete-flagged."
    DiredDeleteFlagged "dired-delete-flagged" "Moves the files with the mark D to the recycle bin."
    DiredDelete "dired-delete" "Moves the marked files, or the one at the cursor, to the recycle bin."
    DiredCopy "dired-copy" "Copies the marked files, or the one at the cursor."
    DiredMove "dired-move" "Moves the marked files, or gives the one at the cursor a new name."
    DiredMakeFolder "dired-make-folder" "Makes a folder."
    DiredEditNames "dired-edit-names" "Starts to change the names as text."
    DiredFinishNames "dired-finish-names" "Shows what the new names change, and the second time does it."
    DiredStopNames "dired-stop-names" "Stops the change of names and brings the old ones back."
}

impl Command {
    /// Whether the command goes to a far place in the text.
    pub const fn is_scroll(self) -> bool {
        matches!(self, Self::PageUp | Self::PageDown | Self::StartOfFile | Self::EndOfFile)
    }

    /// Whether the command works only in a listing of `dired`. Those commands are the last ones.
    pub const fn needs_listing(self) -> bool {
        self as usize >= Self::DiredOpen as usize
    }

    /// Whether the command works only with Telegram.
    pub const fn needs_telegram(self) -> bool {
        matches!(
            self,
            Self::TelegramOpen | Self::TelegramSend | Self::TelegramQuit | Self::TelegramSignOut
        )
    }

    pub const fn is_deletion(self) -> bool {
        matches!(
            self,
            Self::DeleteLeft | Self::DeleteRight | Self::DeleteWordLeft | Self::DeleteWordRight
        )
    }

    /// Whether the command moves in the text of a file or changes it.
    pub const fn works_on_text(self) -> bool {
        !matches!(
            self,
            Self::OpenFile
                | Self::Dired
                | Self::DiredJump
                | Self::SwitchFile
                | Self::CloseFile
                | Self::Save
                | Self::SaveAll
                | Self::Quit
                | Self::RunCommand
                | Self::Cancel
                | Self::StageFile
                | Self::Commit
                | Self::OpenTerminal
                | Self::OtherPane
                | Self::Accept
                | Self::Refuse
                | Self::InstallPlugin
                | Self::UpdatePlugins
                | Self::RestorePlugin
                | Self::Telegram
                | Self::TelegramSignOut
        )
    }
}

/// The keys in a listing of `dired`. The other keys do there what they do in a file.
pub const LISTING_KEYS: &[(&str, Command)] = &[
    ("n", Command::Down),
    ("SPC", Command::Down),
    ("p", Command::Up),
    ("RET", Command::DiredOpen),
    ("f", Command::DiredOpen),
    ("e", Command::DiredOpen),
    ("^", Command::DiredUp),
    ("TAB", Command::DiredUnfold),
    ("i", Command::DiredUnfold),
    ("g", Command::DiredRefresh),
    ("s", Command::DiredSort),
    ("(", Command::DiredDetails),
    ("C-x M-o", Command::DiredHideIgnored),
    ("C-o", Command::DiredPreview),
    ("q", Command::DiredQuit),
    ("m", Command::DiredMark),
    ("* m", Command::DiredMark),
    ("u", Command::DiredUnmark),
    ("* u", Command::DiredUnmark),
    ("DEL", Command::DiredUnmarkBackward),
    ("* DEL", Command::DiredUnmarkBackward),
    ("U", Command::DiredUnmarkAll),
    ("* !", Command::DiredUnmarkAll),
    ("t", Command::DiredToggleMarks),
    ("* t", Command::DiredToggleMarks),
    ("* /", Command::DiredMarkFolders),
    ("d", Command::DiredFlag),
    ("x", Command::DiredDeleteFlagged),
    ("D", Command::DiredDelete),
    ("C", Command::DiredCopy),
    ("R", Command::DiredMove),
    ("+", Command::DiredMakeFolder),
    ("C-x C-q", Command::DiredEditNames),
];

/// The keys in a listing while its names change as text.
pub const NAME_KEYS: &[(&str, Command)] = &[
    ("C-c C-c", Command::DiredFinishNames),
    ("C-x C-s", Command::DiredFinishNames),
    ("C-c C-k", Command::DiredStopNames),
    ("RET", Command::Down),
    ("TAB", Command::Down),
];

/// The keys in the list of the chats.
pub const CHATS_KEYS: &[(&str, Command)] = &[
    ("n", Command::Down),
    ("SPC", Command::Down),
    ("p", Command::Up),
    ("RET", Command::TelegramOpen),
    ("q", Command::TelegramQuit),
];

/// The keys in a chat. All letters belong to the message.
pub const CHAT_KEYS: &[(&str, Command)] =
    &[("RET", Command::TelegramSend), ("S-RET", Command::NewLine), ("C-j", Command::NewLine)];

pub const DEFAULT_KEYS: &[(&str, Command)] = &[
    ("C-x C-f", Command::OpenFile),
    ("C-x d", Command::Dired),
    ("C-x C-j", Command::DiredJump),
    ("C-x b", Command::SwitchFile),
    ("C-x k", Command::CloseFile),
    ("C-x C-s", Command::Save),
    ("C-x s", Command::SaveAll),
    ("C-x C-c", Command::Quit),
    ("M-x", Command::RunCommand),
    ("C-g", Command::Cancel),
    ("ESC", Command::Cancel),
    ("C-b", Command::Left),
    ("left", Command::Left),
    ("C-f", Command::Right),
    ("right", Command::Right),
    ("C-p", Command::Up),
    ("up", Command::Up),
    ("C-n", Command::Down),
    ("down", Command::Down),
    ("M-b", Command::WordLeft),
    ("C-left", Command::WordLeft),
    ("M-f", Command::WordRight),
    ("C-right", Command::WordRight),
    ("C-a", Command::StartOfLine),
    ("home", Command::StartOfLine),
    ("C-e", Command::EndOfLine),
    ("end", Command::EndOfLine),
    ("M-v", Command::PageUp),
    ("prior", Command::PageUp),
    ("C-v", Command::PageDown),
    ("next", Command::PageDown),
    ("M-<", Command::StartOfFile),
    ("C-home", Command::StartOfFile),
    ("M->", Command::EndOfFile),
    ("C-end", Command::EndOfFile),
    ("M-.", Command::Define),
    ("M-,", Command::GoBack),
    ("C-h .", Command::Describe),
    ("C-c r", Command::Rename),
    ("C-c y", Command::Accept),
    ("C-c n", Command::Refuse),
    ("M-g n", Command::NextFault),
    ("C-x v a", Command::StageFile),
    ("C-x v c", Command::Commit),
    ("C-x t", Command::OpenTerminal),
    ("C-x o", Command::OtherPane),
    ("C-SPC", Command::SetMark),
    ("C-x h", Command::SelectAll),
    ("C-S-up", Command::CursorAbove),
    ("C-S-down", Command::CursorBelow),
    ("C-w", Command::Cut),
    ("M-w", Command::Copy),
    ("C-y", Command::Paste),
    ("C-S-v", Command::Paste),
    ("C-k", Command::CutToEndOfLine),
    ("DEL", Command::DeleteLeft),
    ("C-d", Command::DeleteRight),
    ("delete", Command::DeleteRight),
    ("M-DEL", Command::DeleteWordLeft),
    ("C-DEL", Command::DeleteWordLeft),
    ("M-d", Command::DeleteWordRight),
    ("RET", Command::NewLine),
    ("TAB", Command::Indent),
    ("C-z", Command::Undo),
    ("C-/", Command::Undo),
    ("C-S-z", Command::Redo),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_of_a_listing_come_last() {
        for command in Command::ALL {
            let is_of_listing =
                command.name().starts_with("dired-") && *command != Command::DiredJump;
            assert_eq!(command.needs_listing(), is_of_listing, "{command:?}");
        }
    }
}
