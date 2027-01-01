use text_editor_text::Motion;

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
    OpenInProject "open-file-in-project" "Finds a file of the project from some letters of its path, and opens it."
    SearchProject "search-project" "Searches the files of the project while you type. An edit in the results changes the files."
    ReplaceInProject "replace-in-project" "Replaces matches in the files of the project. All of them show their new text first."
    OpenMatch "open-match" "Opens the file at the line of the cursor in the results of `search-project`."
    Dired "dired" "Lists a folder. Its keys open, mark, copy and rename files."
    DiredJump "dired-jump" "Lists the folder of the file, with the cursor on the file."
    SwitchFile "switch-file" "Switches to another open file or pane by its name."
    CloseFile "close-file" "Closes the file or the pane with the cursor."
    Save "save" "Formats the file, if its language has a formatter, and saves it."
    SaveAs "save-as" "Saves the text under another name, and continues in the new file."
    SaveAll "save-all" "Saves every changed file."
    Revert "revert-file" "Loads the file from the disk and discards the unsaved changes. An undo restores them."
    RecoverFiles "recover-files" "Opens the files with unsaved changes from an earlier session."
    RestoreSession "restore-session" "Opens the files and the panes of the last session."
    SaveAndQuit "save-and-quit" "Saves the file and closes the editor. It asks the same as `quit`."
    Quit "quit" "Closes the editor. It asks first if there are unsaved changes or a running program."
    RunCommand "run-command" "Runs a command by its name."
    Cancel "cancel" "Cancels the prompt, the key sequence, the list, the selection and the added cursors."
    Left "left" "Moves one character to the left."
    Right "right" "Moves one character to the right."
    Up "up" "Moves one line up."
    Down "down" "Moves one line down."
    WordLeft "word-left" "Moves to the start of the word."
    WordRight "word-right" "Moves to the end of the word."
    StartOfLine "start-of-line" "Moves to the first non-blank character of the line, and then to the first column."
    EndOfLine "end-of-line" "Moves to the end of the line."
    PageUp "page-up" "Moves up by one page."
    PageDown "page-down" "Moves down by one page."
    StartOfFile "start-of-file" "Moves to the start of the file."
    EndOfFile "end-of-file" "Moves to the end of the file."
    GoToLine "go-to-line" "Jumps to a line, or to a line and a column as in 120:8."
    GoToLetters "go-to-letters" "Labels every place on the screen with the two letters that you type. A label jumps there."
    Search "search" "Searches forward while you type. In the prompt, it moves to the next match."
    SearchBackward "search-backward" "Searches backward while you type. In the prompt, it moves to the previous match."
    Replace "replace" "Replaces matches in the file or the selection. Each one shows its new text first."
    Define "go-to-definition" "Jumps to the definition of the name at the cursor."
    References "find-references" "Lists every use of the name at the cursor, and jumps to one."
    Fix "apply-fix" "Applies the fix for the error at the cursor. If there are several, it lists them."
    GoToSymbol "go-to-symbol" "Lists the functions, types and other symbols of the file, and jumps to one."
    SearchSymbols "search-symbols" "Searches the symbols of the project while you type, and jumps to one."
    GoBack "go-back" "Returns to the position before the last jump."
    GoForward "go-forward" "Returns to the position before the last go-back."
    Describe "describe-name" "Shows the documentation of the name at the cursor. q closes it."
    Rename "rename-name" "Renames the name at the cursor in every file, without saving the files."
    Actions "code-actions" "Lists the fixes and refactorings for the cursor or the selection, and applies one."
    NextFault "next-error" "Moves to the next error or warning."
    SolveConflict "solve-conflict" "Moves to the next merge conflict in the file, and takes one version or both."
    Commit "git-commit" "Commits the staged changes."
    StageFile "git-stage" "Stages the saved file."
    OpenTerminal "open-terminal" "Opens a terminal below the file, or moves to it."
    ReadTerminal "read-terminal" "Shows the terminal output as text for movement, search and copies, or returns to the shell."
    RunCode "run-code" "Runs the selection, the cell or the line in the Python prompt of the terminal."
    RunTest "run-test" "Runs the test at the cursor in the terminal."
    RunTests "run-tests" "Runs every test in the folder of the file in the terminal."
    OpenLink "open-link" "Opens the last file and line in the terminal output, and then the one above it."
    OtherPane "other-pane" "Moves to the next pane."
    SplitBelow "split-below" "Splits the pane with the cursor into two, one above the other."
    SplitRight "split-right" "Splits the pane with the cursor into two, side by side."
    ClosePane "close-pane" "Closes the pane with the cursor. Its file stays open, and a program in the terminal continues."
    OnlyPane "close-other-panes" "Closes all panes but the one with the cursor."
    BalancePanes "balance-panes" "Makes the panes in each row and each column equally large."
    SelectEnvironment "select-environment" "Lists the environments of the project and selects one."
    Accept "answer-yes" "Answers yes to the question in the minibuffer."
    Refuse "answer-no" "Answers no to the question in the minibuffer."
    InstallPlugin "install-plugin" "Downloads a plugin from GitHub by its name."
    UpdatePlugins "update-plugins" "Checks GitHub for new plugin versions, and asks before each update."
    RestorePlugin "restore-plugin" "Restores the previous version of a plugin."
    RemovePlugin "remove-plugin" "Removes a plugin with its older versions, and forgets what it was allowed to do."
    LoadPlugin "load-plugin" "Loads a plugin from a package or a .wasm file until the editor closes. Repeat it after each build."
    ListPlugins "list-plugins" "Lists the plugins with their versions. Its keys install, update and remove them."
    SelectTheme "select-theme" "Lists the installed themes and shows the selected one in the window. RET keeps it."
    SelectModeLine "select-mode-line" "Lists the installed mode lines and shows the selected one in the window. RET keeps it."
    SelectKeys "select-keys" "Lists the installed key tables and selects one for the whole editor. RET keeps it."
    TrustFolder "trust-folder" "Trusts a folder with its subfolders, so that programs can run the code in it."
    SetMark "set-mark" "Sets the mark. Each movement then extends the selection."
    SelectAll "select-all" "Selects the whole file."
    WrapLines "wrap-lines" "Wraps the long lines of this buffer at word borders, or lets them scroll to the side again."
    GrowSelection "grow-selection" "Selects the next larger part of the syntax, such as an expression or a function."
    ShrinkSelection "shrink-selection" "Returns to the selection before it last grew."
    CursorAbove "cursor-above" "Adds a cursor on the line above."
    CursorBelow "cursor-below" "Adds a cursor on the line below."
    Cut "cut" "Cuts the selection, or else the line."
    Copy "copy" "Copies the selection, or else the line."
    Paste "paste" "Pastes from the clipboard."
    CutToEndOfLine "cut-to-end-of-line" "Cuts to the end of the line."
    DeleteLeft "delete-left" "Deletes the selection or the character before the cursor."
    DeleteRight "delete-right" "Deletes the selection or the character after the cursor."
    DeleteWordLeft "delete-word-left" "Deletes to the start of the word."
    DeleteWordRight "delete-word-right" "Deletes to the end of the word."
    NewLine "new-line" "Inserts a line break and indents the new line."
    Indent "indent" "Accepts the selected completion, moves to the next placeholder, or indents the line or the selected lines."
    Outdent "outdent" "Moves to the previous placeholder, or removes one indentation unit from the line or the selected lines."
    Comment "comment-lines" "Comments out the line or the selected lines, or uncomments them."
    Undo "undo" "Undoes the last change."
    Redo "redo" "Redoes the last undone change."
    QuitView "quit-view" "Leaves the view of a plugin and shows the last file."
    PluginsInstall "plugins-install" "Installs the newest version of the plugin at the cursor from GitHub."
    PluginsRestore "plugins-restore" "Restores the previous version of the plugin at the cursor."
    PluginsRemove "plugins-remove" "Removes the plugin at the cursor. It asks first."
    PluginsCheck "plugins-check" "Checks GitHub for the newest version of each plugin."
    PluginsDetails "plugins-details" "Shows or hides what the plugin at the cursor needs, and its commands."
    GitStatus "git-status" "Shows the branch and the changed files of the repository."
    GitNext "changes-next" "Moves to the next file, block or commit in *git*, *git log* and *git show*."
    GitPrevious "changes-previous" "Moves to the file, block or commit above in *git*, *git log* and *git show*."
    GitUnfold "changes-unfold" "Shows the changes of the file at the cursor, or folds them, a block or a section."
    GitVisit "changes-open" "Opens the file at the line of the change under the cursor, or shows the commit."
    GitStage "changes-stage" "Stages the file or the block at the cursor, or the selected lines."
    GitUnstage "changes-unstage" "Takes the file, the block or the selected lines out of the staged changes."
    GitDiscard "changes-discard" "Discards the file or the block at the cursor, or the selected lines, after a question."
    GitRefresh "changes-refresh" "Reads the state of the repository again."
    GitCommit "changes-commit" "Opens the message for a commit of the staged changes."
    GitAmend "changes-amend" "Opens the message of the last commit, to change it and to add the staged changes."
    GitPush "changes-push" "Pushes the commits of the current branch to a server. A question offers the branches there."
    GitFetch "changes-fetch" "Gets the new commits of a server, without a change to the files."
    GitPull "changes-pull" "Gets the new commits of a branch on a server, and adds them to the current branch."
    GitSwitch "branch-switch" "Switches to another branch, or to one from a server. Your changes come along."
    GitCreate "branch-create" "Creates a branch and switches to it."
    GitCreateOnly "branch-create-only" "Creates a branch, and stays on the current one."
    GitRename "branch-rename" "Renames a branch."
    GitDelete "branch-delete" "Deletes a branch. It asks first if the branch has commits that no other branch has."
    GitStash "stash" "Moves the changes into the stash, after a question for a message."
    GitStashApply "stash-apply" "Applies the changes in the stash at the cursor or from a list, and keeps them there."
    GitStashPop "stash-pop" "Applies the changes in the stash at the cursor or from a list, and removes them there."
    GitStashDrop "stash-drop" "Removes the changes in the stash at the cursor or from a list, after a question."
    GitContinue "step-continue" "Continues a merge, a rebase or another step that has stopped for a conflict."
    GitSkip "step-skip" "Leaves out the commit at which a rebase has stopped, after a question."
    GitAbort "step-abort" "Aborts a merge, a rebase or another step that has stopped, after a question."
    GitLog "log" "Lists the commits of the current branch."
    GitLogMore "log-more" "Lists twice as many commits in *git log*."
    GitStop "changes-stop" "Stops the push, the fetch or the pull that is running."
    GitOutput "changes-output" "Shows what Git and the server have written in the last push, fetch or pull."
    GitFinish "commit-finish" "Commits with the message in *commit*."
    GitCancel "commit-cancel" "Closes *commit* without a commit. Its text comes back the next time."
    DiredOpen "dired-open" "Opens the file or the folder at the cursor."
    DiredUp "dired-up" "Lists the parent folder, with the cursor on this one."
    DiredUnfold "dired-unfold" "Expands the folder at the cursor in place, or collapses it."
    DiredRefresh "dired-refresh" "Refreshes the listing."
    DiredSort "dired-sort" "Sorts by name, by date or by size, in turn."
    DiredDetails "dired-details" "Shows all columns of ls -l, or the short form."
    DiredHideIgnored "dired-hide-ignored" "Hides or shows the files that Git ignores."
    DiredQuit "dired-quit" "Returns from the listing to the last file."
    DiredPreview "dired-preview" "Previews the file at the cursor in the other pane, or closes the preview."
    DiredMark "dired-mark" "Marks the file at the cursor, or each selected file."
    DiredUnmark "dired-unmark" "Unmarks the file at the cursor, or each selected file."
    DiredUnmarkBackward "dired-unmark-backward" "Moves to the file above and unmarks it."
    DiredUnmarkAll "dired-unmark-all" "Removes all marks."
    DiredToggleMarks "dired-toggle-marks" "Inverts the marks."
    DiredMarkFolders "dired-mark-folders" "Marks all folders."
    DiredFlag "dired-flag-deletion" "Flags the file at the cursor with D, for dired-delete-flagged."
    DiredDeleteFlagged "dired-delete-flagged" "Moves the files flagged with D to the recycle bin."
    DiredDelete "dired-delete" "Moves the marked files, or the one at the cursor, to the recycle bin."
    DiredCopy "dired-copy" "Copies the marked files, or the one at the cursor."
    DiredMove "dired-move" "Moves the marked files, or renames the one at the cursor."
    DiredMakeFolder "dired-make-folder" "Creates a folder."
    DiredEditNames "dired-edit-names" "Makes the file names in the listing editable."
    DiredFinishNames "dired-finish-names" "Shows the renames, and applies them when repeated."
    DiredStopNames "dired-stop-names" "Discards the edited names."
}

/// The names of commands in Emacs. `M-x` finds a command by the start of such a name, and shows the
/// name of the command in this editor.
pub const ALIASES: &[(&str, Command)] = &[
    ("avy-goto-char-2", Command::GoToLetters),
    ("backward-char", Command::Left),
    ("backward-word", Command::WordLeft),
    ("balance-windows", Command::BalancePanes),
    ("beginning-of-buffer", Command::StartOfFile),
    ("beginning-of-line", Command::StartOfLine),
    ("comment-dwim", Command::Comment),
    ("comment-line", Command::Comment),
    ("delete-other-windows", Command::OnlyPane),
    ("delete-window", Command::ClosePane),
    ("desktop-read", Command::RestoreSession),
    ("eglot-code-action-quickfix", Command::Fix),
    ("eglot-code-actions", Command::Actions),
    ("eglot-rename", Command::Rename),
    ("eldoc-doc-buffer", Command::Describe),
    ("end-of-buffer", Command::EndOfFile),
    ("er/contract-region", Command::ShrinkSelection),
    ("er/expand-region", Command::GrowSelection),
    ("eshell", Command::OpenTerminal),
    ("find-file", Command::OpenFile),
    ("forward-char", Command::Right),
    ("forward-word", Command::WordRight),
    ("goto-line", Command::GoToLine),
    ("imenu", Command::GoToSymbol),
    ("isearch-backward", Command::SearchBackward),
    ("isearch-forward", Command::Search),
    ("keyboard-quit", Command::Cancel),
    ("kill-buffer", Command::CloseFile),
    ("kill-line", Command::CutToEndOfLine),
    ("kill-region", Command::Cut),
    ("kill-ring-save", Command::Copy),
    ("list-packages", Command::ListPlugins),
    ("load-library", Command::LoadPlugin),
    ("load-theme", Command::SelectTheme),
    ("magit-status", Command::GitStatus),
    ("mark-whole-buffer", Command::SelectAll),
    ("next-line", Command::Down),
    ("other-window", Command::OtherPane),
    ("package-delete", Command::RemovePlugin),
    ("package-install", Command::InstallPlugin),
    ("package-list-packages", Command::ListPlugins),
    ("previous-line", Command::Up),
    ("project-find-file", Command::OpenInProject),
    ("project-find-regexp", Command::SearchProject),
    ("project-query-replace-regexp", Command::ReplaceInProject),
    ("query-replace", Command::Replace),
    ("replace-string", Command::Replace),
    ("revert-buffer", Command::Revert),
    ("save-buffer", Command::Save),
    ("save-buffers-kill-terminal", Command::Quit),
    ("save-some-buffers", Command::SaveAll),
    ("scroll-down-command", Command::PageUp),
    ("scroll-up-command", Command::PageDown),
    ("set-mark-command", Command::SetMark),
    ("shell", Command::OpenTerminal),
    ("smerge-next", Command::SolveConflict),
    ("split-window-below", Command::SplitBelow),
    ("split-window-right", Command::SplitRight),
    ("switch-to-buffer", Command::SwitchFile),
    ("undo-redo", Command::Redo),
    ("vc-next-action", Command::Commit),
    ("visual-line-mode", Command::WrapLines),
    ("write-file", Command::SaveAs),
    ("xref-find-apropos", Command::SearchSymbols),
    ("xref-find-definitions", Command::Define),
    ("xref-find-references", Command::References),
    ("xref-go-back", Command::GoBack),
    ("yank", Command::Paste),
];

impl Command {
    /// Returns the names of the command in Emacs that start with the input, if it is not empty.
    pub fn aliases(self, input: &str) -> impl Iterator<Item = &'static str> {
        let own = ALIASES.iter().filter(move |(_, command)| *command == self);
        own.map(|(alias, _)| *alias)
            .filter(move |alias| !input.is_empty() && alias.starts_with(input))
    }

    pub fn find(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|command| command.name() == name).copied()
    }

    /// Returns the motion of a command that only moves the cursor. The motion of a page depends on
    /// the view, so it is not included.
    pub const fn motion(self) -> Option<Motion> {
        Some(match self {
            Self::Left => Motion::Left,
            Self::Right => Motion::Right,
            Self::Up => Motion::Up,
            Self::Down => Motion::Down,
            Self::WordLeft => Motion::WordLeft,
            Self::WordRight => Motion::WordRight,
            Self::StartOfLine => Motion::LineStart,
            Self::EndOfLine => Motion::LineEnd,
            Self::StartOfFile => Motion::Start,
            Self::EndOfFile => Motion::End,
            _ => return None,
        })
    }

    /// Whether the command scrolls by a page or more.
    pub const fn is_scroll(self) -> bool {
        matches!(self, Self::PageUp | Self::PageDown | Self::StartOfFile | Self::EndOfFile)
    }

    /// Whether the command works only in a `dired` listing. These commands come last in the enum.
    pub const fn needs_listing(self) -> bool {
        self as usize >= Self::DiredOpen as usize
    }

    /// Whether the command installs, loads, removes or lists plugins.
    pub const fn is_for_plugins(self) -> bool {
        matches!(
            self,
            Self::InstallPlugin
                | Self::UpdatePlugins
                | Self::RestorePlugin
                | Self::RemovePlugin
                | Self::LoadPlugin
                | Self::ListPlugins
                | Self::PluginsInstall
                | Self::PluginsRestore
                | Self::PluginsRemove
                | Self::PluginsCheck
                | Self::PluginsDetails
        )
    }

    /// Whether the command belongs to the Git view. These commands come before those of a listing.
    pub const fn is_for_git_view(self) -> bool {
        self as usize >= Self::GitStatus as usize && !self.needs_listing()
    }

    pub const fn is_deletion(self) -> bool {
        matches!(
            self,
            Self::DeleteLeft | Self::DeleteRight | Self::DeleteWordLeft | Self::DeleteWordRight
        )
    }

    /// Whether only the user can run the command, and no key table and no macro. It approves something,
    /// installs, renames or commits without a question, sends something to a server, or can type into the
    /// terminal.
    pub const fn needs_user(self) -> bool {
        matches!(
            self,
            Self::Accept
                | Self::Refuse
                | Self::TrustFolder
                | Self::PluginsInstall
                | Self::PluginsRestore
                | Self::DiredFinishNames
                | Self::GitFinish
                | Self::GitPush
                | Self::Paste
                | Self::RunCode
                | Self::RunTest
                | Self::RunTests
        )
    }

    /// Whether the command moves the cursors, selects or copies. Such a command also works in a
    /// read-only document.
    pub const fn only_reads(self) -> bool {
        matches!(
            self,
            Self::Left
                | Self::Right
                | Self::Up
                | Self::Down
                | Self::WordLeft
                | Self::WordRight
                | Self::StartOfLine
                | Self::EndOfLine
                | Self::PageUp
                | Self::PageDown
                | Self::StartOfFile
                | Self::EndOfFile
                | Self::SetMark
                | Self::SelectAll
                | Self::CursorAbove
                | Self::CursorBelow
                | Self::Copy
                | Self::Search
                | Self::SearchBackward
                | Self::GoToLine
                | Self::GoToLetters
        )
    }

    /// Whether the command works at the cursors of the text with the keyboard focus, which the terminal
    /// lacks.
    pub const fn needs_cursor(self) -> bool {
        self.only_reads()
            || self.is_deletion()
            || matches!(
                self,
                Self::GrowSelection
                    | Self::ShrinkSelection
                    | Self::Cut
                    | Self::CutToEndOfLine
                    | Self::NewLine
                    | Self::Indent
                    | Self::Outdent
                    | Self::Comment
                    | Self::Undo
                    | Self::Redo
            )
    }

    /// Whether the command opens, closes or selects a pane.
    pub const fn is_for_panes(self) -> bool {
        matches!(
            self,
            Self::OtherPane
                | Self::SplitBelow
                | Self::SplitRight
                | Self::ClosePane
                | Self::OnlyPane
                | Self::BalancePanes
        )
    }

    /// Whether the command moves the cursor in a file or edits it.
    pub const fn works_on_text(self) -> bool {
        !self.is_for_git_view()
            && !matches!(
                self,
                Self::OpenFile
                    | Self::Dired
                    | Self::DiredJump
                    | Self::SwitchFile
                    | Self::CloseFile
                    | Self::Save
                    | Self::SaveAs
                    | Self::SaveAll
                    | Self::Revert
                    | Self::SaveAndQuit
                    | Self::Quit
                    | Self::RunCommand
                    | Self::Cancel
                    | Self::StageFile
                    | Self::Commit
                    | Self::SelectEnvironment
                    | Self::OpenTerminal
                    | Self::ReadTerminal
                    | Self::OtherPane
                    | Self::SplitBelow
                    | Self::SplitRight
                    | Self::ClosePane
                    | Self::OnlyPane
                    | Self::BalancePanes
                    | Self::OpenLink
                    | Self::RunTest
                    | Self::RunTests
                    | Self::Accept
                    | Self::Refuse
                    | Self::InstallPlugin
                    | Self::UpdatePlugins
                    | Self::RestorePlugin
                    | Self::RemovePlugin
                    | Self::LoadPlugin
                    | Self::ListPlugins
                    | Self::PluginsInstall
                    | Self::PluginsRestore
                    | Self::PluginsRemove
                    | Self::PluginsCheck
                    | Self::PluginsDetails
                    | Self::SelectTheme
                    | Self::SelectModeLine
                    | Self::TrustFolder
                    | Self::QuitView
            )
    }
}

/// The keys in the results of a search in the project. All other keys work as in a file.
pub const RESULT_KEYS: &[(&str, Command)] = &[("RET", Command::OpenMatch)];

/// The keys in a `dired` listing. All other keys work as in a file.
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

/// The keys in a listing while its file names are editable.
pub const NAME_KEYS: &[(&str, Command)] = &[
    ("C-c C-c", Command::DiredFinishNames),
    ("C-x C-s", Command::DiredFinishNames),
    ("C-c C-k", Command::DiredStopNames),
    ("RET", Command::Down),
    ("TAB", Command::Down),
    ("S-TAB", Command::Up),
];

/// The keys in the terminal, and in its output while that is open as text.
pub const TERMINAL_KEYS: &[(&str, Command)] = &[("C-x C-j", Command::ReadTerminal)];

/// The keys in a view of a plugin without an input. The keys of the plugin take precedence.
pub const VIEW_KEYS: &[(&str, Command)] =
    &[("n", Command::Down), ("SPC", Command::Down), ("p", Command::Up), ("q", Command::QuitView)];

/// The keys in the list of the plugins, which also has the ones in `VIEW_KEYS`.
pub const PLUGIN_LIST_KEYS: &[(&str, Command)] = &[
    ("RET", Command::PluginsDetails),
    ("TAB", Command::PluginsDetails),
    ("i", Command::PluginsInstall),
    ("U", Command::UpdatePlugins),
    ("r", Command::PluginsRestore),
    ("d", Command::PluginsRemove),
    ("g", Command::PluginsCheck),
    ("l", Command::LoadPlugin),
];

/// The keys in a view of a plugin with an input. All letters belong to the input, and the plugin
/// can take RET.
pub const INPUT_KEYS: &[(&str, Command)] =
    &[("S-RET", Command::NewLine), ("C-j", Command::NewLine)];

/// The keys in the `*git*` buffer.
pub const GIT_STATUS_KEYS: &[(&str, Command)] = &[
    ("n", Command::GitNext),
    ("p", Command::GitPrevious),
    ("TAB", Command::GitUnfold),
    ("RET", Command::GitVisit),
    ("s", Command::GitStage),
    ("u", Command::GitUnstage),
    ("k", Command::GitDiscard),
    ("g", Command::GitRefresh),
    ("c c", Command::GitCommit),
    ("c a", Command::GitAmend),
    ("P", Command::GitPush),
    ("f", Command::GitFetch),
    ("F", Command::GitPull),
    ("b b", Command::GitSwitch),
    ("b c", Command::GitCreate),
    ("b n", Command::GitCreateOnly),
    ("b m", Command::GitRename),
    ("b k", Command::GitDelete),
    ("z z", Command::GitStash),
    ("z a", Command::GitStashApply),
    ("z p", Command::GitStashPop),
    ("z k", Command::GitStashDrop),
    ("m m", Command::GitContinue),
    ("m a", Command::GitAbort),
    ("r r", Command::GitContinue),
    ("r s", Command::GitSkip),
    ("r a", Command::GitAbort),
    ("l l", Command::GitLog),
    ("$", Command::GitOutput),
    ("C-c C-k", Command::GitStop),
    ("q", Command::QuitView),
];

/// The keys in the `*git log*` buffer.
pub const GIT_LOG_KEYS: &[(&str, Command)] = &[
    ("n", Command::GitNext),
    ("p", Command::GitPrevious),
    ("RET", Command::GitVisit),
    ("b c", Command::GitCreate),
    ("b n", Command::GitCreateOnly),
    ("+", Command::GitLogMore),
    ("g", Command::GitRefresh),
    ("q", Command::QuitView),
];

/// The keys in the `*git show*` pane, which `q` closes like any other one.
pub const GIT_COMMIT_KEYS: &[(&str, Command)] =
    &[("n", Command::GitNext), ("p", Command::GitPrevious), ("TAB", Command::GitUnfold)];

/// The keys in the `*commit*` buffer and in the pane with the changes below it.
pub const GIT_MESSAGE_KEYS: &[(&str, Command)] =
    &[("C-c C-c", Command::GitFinish), ("C-c C-k", Command::GitCancel)];

pub const DEFAULT_KEYS: &[(&str, Command)] = &[
    ("C-x C-f", Command::OpenFile),
    ("C-x d", Command::Dired),
    ("C-x C-j", Command::DiredJump),
    ("C-x b", Command::SwitchFile),
    ("C-x k", Command::CloseFile),
    ("C-x C-s", Command::Save),
    ("C-x C-w", Command::SaveAs),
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
    ("M-g g", Command::GoToLine),
    ("M-g M-g", Command::GoToLine),
    ("C-'", Command::GoToLetters),
    ("M-g c", Command::GoToLetters),
    ("C-s", Command::Search),
    ("C-r", Command::SearchBackward),
    ("M-%", Command::Replace),
    ("M-.", Command::Define),
    ("M-,", Command::GoBack),
    ("M-?", Command::References),
    ("M-g i", Command::GoToSymbol),
    ("C-x p f", Command::OpenInProject),
    ("C-x p s", Command::SearchSymbols),
    ("C-x p g", Command::SearchProject),
    ("C-x p r", Command::ReplaceInProject),
    ("C-h .", Command::Describe),
    ("C-c r", Command::Rename),
    ("C-c a", Command::Actions),
    ("C-c f", Command::Fix),
    ("C-c y", Command::Accept),
    ("C-c n", Command::Refuse),
    ("M-g n", Command::NextFault),
    ("C-c m", Command::SolveConflict),
    ("M-g l", Command::OpenLink),
    ("C-x g", Command::GitStatus),
    ("C-x v a", Command::StageFile),
    ("C-x v c", Command::Commit),
    ("C-RET", Command::RunCode),
    ("C-x t", Command::OpenTerminal),
    ("C-x o", Command::OtherPane),
    ("C-x 2", Command::SplitBelow),
    ("C-x 3", Command::SplitRight),
    ("C-x 0", Command::ClosePane),
    ("C-x 1", Command::OnlyPane),
    ("C-x +", Command::BalancePanes),
    ("C-c t", Command::RunTest),
    ("C-c T", Command::RunTests),
    ("C-SPC", Command::SetMark),
    ("C-x h", Command::SelectAll),
    ("C-=", Command::GrowSelection),
    ("M-=", Command::ShrinkSelection),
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
    ("S-TAB", Command::Outdent),
    ("M-;", Command::Comment),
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

    #[test]
    fn a_name_in_emacs_is_not_the_name_of_a_command() {
        assert!(ALIASES.is_sorted_by_key(|(alias, _)| alias));
        for (alias, command) in ALIASES {
            assert!(Command::ALL.iter().all(|own| own.name() != *alias), "{alias}");
            assert!(command.aliases(alias).eq([*alias]), "{alias}");
            assert_eq!(command.aliases("").count(), 0);
        }
    }
}
