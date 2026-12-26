use crate::{FromPlugin, View, difference};

/// The state of a view in the editor. A plugin builds its whole view after each change, and this finds
/// the messages that bring the editor to the same state.
#[derive(Clone, Debug, Default)]
pub struct Mirror {
    view: Option<View>,
    /// The number of [`FromPlugin::Change`] messages since the last [`FromPlugin::Open`].
    changes: u32,
}

impl Mirror {
    /// Returns the last state of the view.
    pub const fn view(&self) -> Option<&View> {
        self.view.as_ref()
    }

    /// Returns the messages for a new state of the view. The editor uses the text of the input only
    /// when the view opens.
    pub fn update(&mut self, new: View) -> Vec<FromPlugin> {
        let is_same = |old: &View| {
            let prompt = |view: &View| view.input.as_ref().map(|input| input.prompt.clone());
            (old.id, &old.name, &old.kind) == (new.id, &new.name, &new.kind)
                && prompt(old) == prompt(&new)
        };
        let mut messages = Vec::new();
        match self.view.as_ref().filter(|old| is_same(old)) {
            None => {
                self.changes = 0;
                messages.push(FromPlugin::Open(new.clone()));
            }
            Some(old) => {
                if let Some((first, end, lines)) = difference(&old.lines, &new.lines) {
                    self.changes = self.changes.wrapping_add(1);
                    messages.push(FromPlugin::Change { view: new.id, first, end, lines });
                }
                let (status, is_unfinished) = (new.status.clone(), new.is_unfinished);
                if (&old.status, old.is_unfinished) != (&status, is_unfinished) {
                    messages.push(FromPlugin::Status { view: new.id, status, is_unfinished });
                }
            }
        }
        self.view = Some(new);
        messages
    }

    /// Whether the editor has all lines of the view. `changes` is the number in
    /// [`ToPlugin::Shown`](crate::ToPlugin::Shown).
    pub const fn is_current(&self, changes: u32) -> bool {
        self.view.is_some() && self.changes == changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, Line, Piece, Tone, ViewId};

    fn view(texts: &[&str]) -> View {
        let line = |text: &&str| {
            let piece = Piece { cell: 0, text: (*text).to_owned(), tone: Tone::Plain };
            Line { pieces: vec![piece], ..Line::default() }
        };
        View {
            id: ViewId(1),
            name: "Anna".into(),
            kind: "chat".into(),
            status: String::new(),
            is_unfinished: false,
            lines: texts.iter().map(line).collect(),
            input: Some(Input { prompt: "> ".into(), text: String::new() }),
        }
    }

    #[test]
    fn only_the_differences_are_sent() {
        let mut mirror = Mirror::default();
        assert!(!mirror.is_current(0));
        assert_eq!(mirror.update(view(&["one", "two"])), [FromPlugin::Open(view(&["one", "two"]))]);
        assert!(mirror.is_current(0));
        assert_eq!(mirror.update(view(&["one", "two"])), []);

        let lines = view(&["three"]).lines;
        let change = FromPlugin::Change { view: ViewId(1), first: 2, end: 2, lines };
        assert_eq!(mirror.update(view(&["one", "two", "three"])), [change]);
        assert!(!mirror.is_current(0) && mirror.is_current(1));

        let offline = View { status: "offline".into(), ..view(&["one", "two", "three"]) };
        let status =
            FromPlugin::Status { view: ViewId(1), status: "offline".into(), is_unfinished: false };
        assert_eq!(mirror.update(offline), [status]);
        assert!(mirror.is_current(1));

        let renamed = View { name: "Ben".into(), ..view(&["one"]) };
        assert_eq!(mirror.update(renamed.clone()), [FromPlugin::Open(renamed)]);
        assert!(mirror.is_current(0));
    }
}
