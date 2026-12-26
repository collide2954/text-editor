//! The state of the plugin, which is the key sequence of the user and the page of the list.

use std::time::Duration;

use text_editor_interface::{Binding, FromPlugin, Guide, Line, Pending, ToPlugin};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::{Instant, sleep_until};

use crate::list::{Style, pages};

/// The pause before the list opens. which-key in Emacs waits 1 second. Half of it is still longer than
/// the time between the keys of a sequence that the user knows, so the list does not open for them.
pub const PAUSE: Duration = Duration::from_millis(500);

/// The first key of the commands for the list.
const OWN: &str = "C-h";

#[derive(Debug, Default)]
struct WhichKey {
    /// The key sequence, until it ends.
    pending: Option<Pending>,
    /// The end of the pause, or `None` if the list is open or no key is pending.
    due: Option<Instant>,
    page: usize,
    style: Style,
}

/// Runs the plugin until the editor closes the connection.
pub async fn run(mut messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    let mut keys = WhichKey::default();
    loop {
        let due = keys.due;
        let pause = async {
            match due {
                Some(due) => sleep_until(due).await,
                None => std::future::pending().await,
            }
        };
        let guide = select! {
            biased;
            message = messages.recv() => {
                let Some(message) = message else { return };
                keys.hear(message)
            }
            () = pause => keys.show(),
        };
        if let Some(guide) = guide
            && editor.send(FromPlugin::Guide(guide)).is_err()
        {
            return;
        }
    }
}

impl WhichKey {
    /// Handles a message of the editor, and returns the new list if it changes.
    fn hear(&mut self, message: ToPlugin) -> Option<Guide> {
        match message {
            ToPlugin::Pending(pending) => {
                // An open list changes at once.
                let is_open = self.pending.is_some() && self.due.is_none();
                self.page = 0;
                self.pending = pending;
                self.due = None;
                if is_open {
                    return self.show();
                }
                self.due = self.pending.is_some().then(|| Instant::now() + PAUSE);
                None
            }
            ToPlugin::Run { command, .. } => {
                let count = self.pages().len().max(1);
                match command.as_str() {
                    "which-key-next-page" => self.page = (self.page + 1) % count,
                    "which-key-previous-page" => self.page = (self.page + count - 1) % count,
                    "which-key-descriptions" => {
                        self.page = 0;
                        self.style = match self.style {
                            Style::Names => Style::Descriptions,
                            Style::Descriptions => Style::Names,
                        };
                    }
                    _ => return None,
                }
                self.show()
            }
            _ => None,
        }
    }

    fn pages(&self) -> Vec<Vec<Line>> {
        self.pending.as_ref().map_or_else(Vec::new, |Pending { next, width, lines, .. }| {
            pages(next, self.style, (*width).into(), (*lines).into())
        })
    }

    /// Returns the current page of the list.
    fn show(&mut self) -> Option<Guide> {
        self.due = None;
        let mut pages = self.pages();
        let Pending { number, next, .. } = self.pending.as_ref()?;
        let count = pages.len();
        let is_own = |Binding { keys, .. }: &Binding| keys.split(' ').next() == Some(OWN);
        let page = self.page + 1;
        let other = if page < count { "next" } else { "first" };
        let note = match count {
            0 | 1 => String::new(),
            _ if next.iter().any(is_own) => format!("{page} of {count}"),
            _ => format!("{page} of {count}, {OWN} n shows the {other} page"),
        };
        let lines = pages.get_mut(self.page).map(std::mem::take)?;
        Some(Guide { number: *number, lines, note })
    }
}
