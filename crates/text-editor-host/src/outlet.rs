use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use text_editor_protocol::{Event, FileId};

pub type Tell = Arc<dyn Fn(Event) + Send + Sync>;

struct Open {
    tell: Tell,
    /// The number of highlighted lines of each file in the window.
    lines: BTreeMap<FileId, usize>,
}

/// The event channel from a thread to the window. The host can close it at any time, even when the
/// thread hangs in the code of a plugin.
#[derive(Clone)]
pub struct Outlet(Arc<Mutex<Option<Open>>>);

impl Outlet {
    pub fn new(tell: Tell) -> Self {
        Self(Arc::new(Mutex::new(Some(Open { tell, lines: BTreeMap::new() }))))
    }

    pub fn tell(&self, event: Event) {
        let mut open = self.lock();
        let Some(open) = &mut *open else { return };
        if let Event::Colors { file, removed, lines, .. } = &event {
            let count = open.lines.entry(*file).or_default();
            *count = (*count + lines.len()).saturating_sub(*removed);
        }
        (open.tell)(event);
    }

    /// Drops all further events, and returns the number of highlighted lines of each file.
    pub fn close(&self) -> BTreeMap<FileId, usize> {
        self.lock().take().map_or_default(|open| open.lines)
    }

    /// Closes the channel after `limit`, unless its thread exits first.
    pub fn close_after(&self, limit: Duration) {
        let way = Arc::downgrade(&self.0);
        thread::spawn(move || {
            thread::sleep(limit);
            if let Some(way) = way.upgrade() {
                Self(way).close();
            }
        });
    }

    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
