//! The key table of a plugin, with modes that change the meaning of keys. It contains only data,
//! and the window interprets it, so that no key waits for the code of a plugin.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer};
use text_editor_text::{Movement, Object};
use toml::Spanned;

/// The name in a key sequence that stands for any typed character.
pub const CHARACTER: &str = "CHAR";

/// The name of the position after the last typed text.
pub const TYPED_END: char = '^';

/// The key table of a plugin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeysFile {
    pub start: Start,
    pub modes: Vec<Mode>,
    pub names: Vec<Name>,
}

/// A short name for a command in `M-x`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub name: String,
    pub command: String,
    /// The line in the file, counted from 1.
    pub line: usize,
}

/// The modes, by their index, that each place starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub file: usize,
    pub prompt: usize,
    /// A listing, a view of a plugin without an input, or a read-only document.
    pub view: usize,
    /// A view of a plugin with an input.
    pub input: usize,
    /// The mode for text that the mouse or a command has selected.
    pub selection: usize,
    /// The mode in which an operator waits for its target.
    pub target: usize,
}

/// The shape of the cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cursor {
    /// A thin line between two characters.
    #[default]
    Bar,
    /// The whole cell of a character.
    Block,
    /// The lower edge of the cell.
    Underline,
}

/// The effect of a movement in a mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Moves {
    /// Only the cursor moves.
    #[default]
    Cursor,
    /// The selection grows by characters, by lines or by columns.
    Characters,
    Lines,
    Block,
}

impl Moves {
    /// Whether the mode keeps a selection that movements extend.
    pub const fn extends(self) -> bool {
        !matches!(self, Self::Cursor)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    /// The text in the mode line, such as `<N>`.
    pub tag: String,
    pub cursor: Cursor,
    /// Whether typed characters are inserted. The cursor is then between two characters, and
    /// otherwise on one.
    pub types: bool,
    /// Whether typed characters replace the ones after the cursor.
    pub replaces: bool,
    /// Whether digits are the count of the next command.
    pub counts: bool,
    pub moves: Moves,
    /// The modes that take the place of this one in a prompt, and in a listing or a view without an
    /// input.
    pub prompt: Option<usize>,
    pub view: Option<usize>,
    /// The keys that take precedence over those of the listing or the view.
    pub keys: Vec<Binding>,
    /// The keys that a listing or a view can replace.
    pub after: Vec<Binding>,
}

/// A key sequence with its steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub keys: String,
    pub steps: Vec<Step>,
    /// The words of the steps in the file, for a list of the keys.
    pub words: String,
    /// The line in the file, counted from 1.
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A command of the editor or of the plugin itself.
    Command(String),
    Go(Goal),
    Select(Target),
    /// Runs an operator on the target, or on the selection. Without both, it waits for a target in
    /// a mode, which is the one of [`Start::target`] if there is no other.
    Operate(Operator, Option<Target>, Option<usize>),
    Mode(usize),
    /// Runs one command in another mode.
    Once(usize),
    /// Handles a key as if there were no modes.
    Press(String),
    /// The next key sequence has the meaning that it has without modes.
    Literal,
    /// Inserts a register beside the cursor, or in place of the selection.
    Put {
        is_after: bool,
    },
    OpenLine {
        is_above: bool,
    },
    /// The cursor goes to the other end of the selection, or to the other column of a block.
    SwapEnds {
        in_line: bool,
    },
    /// Extends a block to the end of each line.
    ToLineEnds,
    /// Adds a cursor at the start of each selection, or at its end. In a block, each line gets one.
    Cursors {
        at_ends: bool,
    },
    /// The character names the register for the next command.
    Register,
    /// Repeats the last change.
    Repeat,
    /// Scrolls so that the line of the cursor is at this part of the view.
    Place(Edge),
    /// Names the position of the cursor with the typed character.
    Mark,
    /// Selects the text of the last selection in a mode.
    SelectAgain,
    /// Records the next keys under the typed character. The first key of this sequence ends it.
    Record,
    /// Runs the recorded keys with the typed character, or the last ones again.
    Play {
        is_again: bool,
    },
}

impl Step {
    /// Whether the steps after this one run only if it does not fail.
    pub const fn is_needed(&self) -> bool {
        matches!(self, Self::Operate(..) | Self::Put { .. } | Self::Cursors { .. })
    }

    /// Whether the step edits the text, so that it does nothing in a read-only document.
    pub const fn edits(&self) -> bool {
        match self {
            Self::Operate(operator, ..) => !matches!(operator, Operator::Copy),
            Self::Put { .. } | Self::OpenLine { .. } | Self::Cursors { .. } => true,
            _ => false,
        }
    }
}

/// The goal of a movement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Text(Movement),
    Up,
    Down,
    /// The row above, which can be another part of the same line if the line is wrapped.
    RowUp,
    RowDown,
    /// Searches for the character in the line.
    Find {
        is_forward: bool,
        is_before: bool,
    },
    FindAgain {
        is_opposite: bool,
    },
    /// The position after the text that a command changed last.
    ChangeEnd,
    /// Scrolls, and moves the cursor as far. A scroll by lines moves it only if its line would not be
    /// visible.
    Scroll {
        by: Scroll,
        is_down: bool,
    },
    /// The first letter of a visible line.
    Screen(Edge),
    /// Asks for a text, and goes to its next match.
    Search {
        is_forward: bool,
    },
    /// The next match of the last search, in its direction or in the other one.
    Match {
        is_opposite: bool,
    },
    /// The next match of the word at the cursor.
    WordMatch {
        is_forward: bool,
    },
    /// The position with this name, or with the typed character as its name.
    Mark {
        name: Option<char>,
        is_line: bool,
    },
}

impl Goal {
    pub const fn is_by_rows(self) -> bool {
        matches!(self, Self::RowUp | Self::RowDown)
    }

    /// Whether the movement can go far, so that the user can return to the position before it.
    pub const fn is_jump(self) -> bool {
        match self {
            Self::Text(movement) => movement.is_jump(),
            Self::Mark { name, .. } => name.is_none(),
            Self::Match { .. } | Self::WordMatch { .. } | Self::Screen(_) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    Lines,
    HalfPage,
    Pages,
}

/// A part of the visible lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Go(Goal),
    /// The line of the cursor, or as many lines as the count.
    Lines,
    Object {
        object: Object,
        is_around: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    /// Deletes the text, but keeps a line with its indentation in place of lines.
    Change,
    Copy,
    Lower,
    Upper,
    SwapCase,
    Indent,
    Outdent,
    /// Indents the lines by the code around them.
    Reindent,
    Comment,
    Join {
        keeps_space: bool,
    },
    /// Replaces each character with the typed one.
    Replace,
}

const OPERATORS: &[(&str, Operator)] = &[
    ("delete", Operator::Delete),
    ("change", Operator::Change),
    ("copy", Operator::Copy),
    ("lower", Operator::Lower),
    ("upper", Operator::Upper),
    ("swap-case", Operator::SwapCase),
    ("indent", Operator::Indent),
    ("outdent", Operator::Outdent),
    ("reindent", Operator::Reindent),
    ("comment", Operator::Comment),
    ("join", Operator::Join { keeps_space: false }),
    ("join-directly", Operator::Join { keeps_space: true }),
    ("replace", Operator::Replace),
];

const GOALS: &[(&str, Goal)] = &[
    ("up", Goal::Up),
    ("down", Goal::Down),
    ("row-up", Goal::RowUp),
    ("row-down", Goal::RowDown),
    ("find", Goal::Find { is_forward: true, is_before: false }),
    ("find-before", Goal::Find { is_forward: true, is_before: true }),
    ("find-backward", Goal::Find { is_forward: false, is_before: false }),
    ("find-backward-before", Goal::Find { is_forward: false, is_before: true }),
    ("change-end", Goal::ChangeEnd),
    ("mark", Goal::Mark { name: None, is_line: false }),
    ("mark-line", Goal::Mark { name: None, is_line: true }),
    ("typed-end", Goal::Mark { name: Some(TYPED_END), is_line: false }),
    ("scroll-down", Goal::Scroll { by: Scroll::Lines, is_down: true }),
    ("scroll-up", Goal::Scroll { by: Scroll::Lines, is_down: false }),
    ("half-page-down", Goal::Scroll { by: Scroll::HalfPage, is_down: true }),
    ("half-page-up", Goal::Scroll { by: Scroll::HalfPage, is_down: false }),
    ("page-down", Goal::Scroll { by: Scroll::Pages, is_down: true }),
    ("page-up", Goal::Scroll { by: Scroll::Pages, is_down: false }),
    ("screen-top", Goal::Screen(Edge::Top)),
    ("screen-middle", Goal::Screen(Edge::Middle)),
    ("screen-bottom", Goal::Screen(Edge::Bottom)),
    ("search", Goal::Search { is_forward: true }),
    ("search-backward", Goal::Search { is_forward: false }),
    ("match", Goal::Match { is_opposite: false }),
    ("match-opposite", Goal::Match { is_opposite: true }),
    ("word-match", Goal::WordMatch { is_forward: true }),
    ("word-match-backward", Goal::WordMatch { is_forward: false }),
    ("find-again", Goal::FindAgain { is_opposite: false }),
    ("find-opposite", Goal::FindAgain { is_opposite: true }),
];

/// The steps of one word.
const STEPS: &[(&str, Step)] = &[
    ("put-after", Step::Put { is_after: true }),
    ("put-before", Step::Put { is_after: false }),
    ("open-below", Step::OpenLine { is_above: false }),
    ("open-above", Step::OpenLine { is_above: true }),
    ("swap-ends", Step::SwapEnds { in_line: false }),
    ("swap-columns", Step::SwapEnds { in_line: true }),
    ("to-line-ends", Step::ToLineEnds),
    ("cursors-at-starts", Step::Cursors { at_ends: false }),
    ("cursors-at-ends", Step::Cursors { at_ends: true }),
    ("literal", Step::Literal),
    ("register", Step::Register),
    ("repeat", Step::Repeat),
    ("line-to-top", Step::Place(Edge::Top)),
    ("line-to-middle", Step::Place(Edge::Middle)),
    ("line-to-bottom", Step::Place(Edge::Bottom)),
    ("mark", Step::Mark),
    ("select-again", Step::SelectAgain),
    ("record", Step::Record),
    ("play", Step::Play { is_again: false }),
    ("play-again", Step::Play { is_again: true }),
];

fn find<T: Clone>(list: &[(&str, T)], name: &str) -> Option<T> {
    list.iter().find(|(own, _)| *own == name).map(|(_, value)| value.clone())
}

fn goal(name: &str) -> Option<Goal> {
    find(GOALS, name).or_else(|| name.parse().ok().map(Goal::Text))
}

fn target(name: &str) -> Option<Target> {
    let object = |name: &str, is_around| {
        name.parse().ok().map(|object| Target::Object { object, is_around })
    };
    match name.split_once('-') {
        _ if name == "lines" => Some(Target::Lines),
        Some(("inside", rest)) => object(rest, false),
        Some(("around", rest)) if goal(name).is_none() => object(rest, true),
        _ => goal(name).map(Target::Go),
    }
}

/// The parts of the file, before the names of modes and sets are found.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    start: StartSource,
    mode: BTreeMap<Spanned<String>, ModeSource>,
    set: BTreeMap<Spanned<String>, BTreeMap<Spanned<String>, Words>>,
    #[serde(default)]
    names: BTreeMap<Spanned<String>, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartSource {
    file: Spanned<String>,
    prompt: Spanned<String>,
    view: Spanned<String>,
    input: Spanned<String>,
    selection: Spanned<String>,
    target: Spanned<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeSource {
    tag: Spanned<String>,
    #[serde(default)]
    cursor: Cursor,
    #[serde(default)]
    types: bool,
    #[serde(default)]
    replaces: bool,
    #[serde(default)]
    counts: bool,
    #[serde(default)]
    moves: Moves,
    prompt: Option<Spanned<String>>,
    view: Option<Spanned<String>>,
    #[serde(default)]
    keys: Vec<Spanned<String>>,
    #[serde(default)]
    after: Vec<Spanned<String>>,
}

/// One step or a list of steps.
struct Words(Vec<String>);

impl<'de> Deserialize<'de> for Words {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged, expecting = "a key needs one step or a list of steps")]
        enum Form {
            One(String),
            Several(Vec<String>),
        }
        Ok(Self(match Form::deserialize(source)? {
            Form::One(step) => vec![step],
            Form::Several(steps) => steps,
        }))
    }
}

/// The text of the file, for the line numbers in the messages.
struct Lines<'a>(&'a str);

impl Lines<'_> {
    fn of(&self, at: usize) -> usize {
        self.0.bytes().take(at).filter(|byte| *byte == b'\n').count() + 1
    }

    fn wrong<T>(&self, at: usize, reason: &str) -> Result<T, String> {
        Err(format!("line {} of its keys: {reason}", self.of(at)))
    }
}

/// The names of the modes and the text of the file.
struct Reader<'a> {
    lines: Lines<'a>,
    names: Vec<String>,
}

impl Reader<'_> {
    fn mode(&self, name: &str, at: usize) -> Result<usize, String> {
        match self.names.iter().position(|own| own == name) {
            Some(mode) => Ok(mode),
            None => self.lines.wrong(at, &format!("there is no mode {name:?}")),
        }
    }

    fn named(&self, name: &Spanned<String>) -> Result<usize, String> {
        self.mode(name.get_ref(), name.span().start)
    }

    fn step(&self, text: &str, at: usize) -> Result<Step, String> {
        let unknown =
            |kind: &str, name: &str| self.lines.wrong(at, &format!("{name:?} is not a {kind}"));
        let words: Vec<_> = text.split(' ').collect();
        Ok(match words.as_slice() {
            ["mode", name] => Step::Mode(self.mode(name, at)?),
            ["once", name] => Step::Once(self.mode(name, at)?),
            ["press", key] => Step::Press((*key).to_owned()),
            ["go", name] => match goal(name) {
                Some(goal) => Step::Go(goal),
                None => return unknown("movement", name),
            },
            ["select", name] => match target(name) {
                Some(target) => Step::Select(target),
                None => return unknown("part of the text", name),
            },
            [name] => find(STEPS, name)
                .or_else(|| find(OPERATORS, name).map(|own| Step::Operate(own, None, None)))
                .unwrap_or_else(|| Step::Command((*name).to_owned())),
            [name, rest @ ..] => {
                let Some(operator) = find(OPERATORS, name) else { return unknown("step", text) };
                match rest {
                    ["in", mode] => Step::Operate(operator, None, Some(self.mode(mode, at)?)),
                    [name] if target(name).is_some() => Step::Operate(operator, target(name), None),
                    _ => return unknown("step", text),
                }
            }
            [] => return unknown("step", text),
        })
    }
}

impl KeysFile {
    /// Reads the file. A message names the line of the mistake.
    pub fn read(text: &str) -> Result<Self, String> {
        let lines = Lines(text);
        let source: Source = match toml::from_str(text) {
            Ok(source) => source,
            Err(error) => {
                return lines.wrong(error.span().map_or(0, |span| span.start), error.message());
            }
        };
        let names = source.mode.keys().map(|name| name.get_ref().clone()).collect();
        let reader = Reader { lines, names };
        let mut sets = BTreeMap::new();
        for (name, bindings) in &source.set {
            let mut read = Vec::new();
            for (keys, Words(words)) in bindings {
                let at = keys.span().start;
                let steps =
                    words.iter().map(|step| reader.step(step, at)).collect::<Result<_, _>>()?;
                let (words, line) = (words.join(", "), reader.lines.of(at));
                read.push(Binding { keys: keys.get_ref().clone(), steps, words, line });
            }
            sets.insert(name.get_ref().as_str(), read);
        }
        let mut used = BTreeSet::new();
        let mut bindings = |names: &[Spanned<String>]| {
            let mut bindings = Vec::new();
            for name in names {
                let Some(set) = sets.get(name.get_ref().as_str()) else {
                    let reason = format!("there is no set {:?}", name.get_ref());
                    return reader.lines.wrong(name.span().start, &reason);
                };
                used.insert(name.get_ref().clone());
                bindings.extend(set.iter().cloned());
            }
            Ok(bindings)
        };
        let mut modes = Vec::new();
        for (name, mode) in &source.mode {
            modes.push(Mode {
                name: name.get_ref().clone(),
                tag: mode.tag.get_ref().clone(),
                cursor: mode.cursor,
                types: mode.types || mode.replaces,
                replaces: mode.replaces,
                counts: mode.counts,
                moves: mode.moves,
                prompt: mode.prompt.as_ref().map(|name| reader.named(name)).transpose()?,
                view: mode.view.as_ref().map(|name| reader.named(name)).transpose()?,
                keys: bindings(&mode.keys)?,
                after: bindings(&mode.after)?,
            });
        }
        if let Some(name) = source.set.keys().find(|name| !used.contains(name.get_ref())) {
            let reason = format!("no mode has the set {:?}", name.get_ref());
            return reader.lines.wrong(name.span().start, &reason);
        }
        let from = &source.start;
        let start = Start {
            file: reader.named(&from.file)?,
            prompt: reader.named(&from.prompt)?,
            view: reader.named(&from.view)?,
            input: reader.named(&from.input)?,
            selection: reader.named(&from.selection)?,
            target: reader.named(&from.target)?,
        };
        let names = source.names.iter().map(|(name, command)| Name {
            name: name.get_ref().clone(),
            command: command.clone(),
            line: reader.lines.of(name.span().start),
        });
        let file = Self { start, modes, names: names.collect() };
        for (mode, name) in source.mode.keys().enumerate() {
            if file.is_entered(mode) && !file.has_way_out(mode) {
                let reason = format!("no key leaves the mode {:?}", name.get_ref());
                return reader.lines.wrong(name.span().start, &reason);
            }
        }
        Ok(file)
    }

    fn steps(&self) -> impl Iterator<Item = &Step> {
        let bindings = self.modes.iter().flat_map(|mode| mode.keys.iter().chain(&mode.after));
        bindings.flat_map(|binding| &binding.steps)
    }

    /// Whether a key or a selection leads to a mode. The other modes end with their place.
    fn is_entered(&self, mode: usize) -> bool {
        mode == self.start.selection
            || self.steps().any(|step| matches!(step, Step::Mode(own) if *own == mode))
    }

    /// Whether the keys of a mode lead to the mode that a file starts with. The next key ends a mode
    /// that waits for a target.
    fn has_way_out(&self, mode: usize) -> bool {
        let mut seen = vec![mode];
        let mut place = 0;
        while let Some(&mode) = seen.get(place) {
            if mode == self.start.file || self.is_target(mode) {
                return true;
            }
            let own = &self.modes[mode];
            for step in own.keys.iter().chain(&own.after).flat_map(|binding| &binding.steps) {
                if let Step::Mode(next) = step
                    && !seen.contains(next)
                {
                    seen.push(*next);
                }
            }
            place += 1;
        }
        false
    }

    /// Whether an operator waits for its target in this mode.
    pub fn is_target(&self, mode: usize) -> bool {
        mode == self.start.target
            || self
                .steps()
                .any(|step| matches!(step, Step::Operate(_, _, Some(own)) if *own == mode))
    }
}
