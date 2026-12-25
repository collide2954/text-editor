mod desk;
mod lines;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};

use text_editor_cells::Format;
use text_editor_protocol::FileId;
use text_editor_text::Text;

use crate::outlet::Tell;
use desk::Desk;
pub use desk::Job;

/// A document as it is when its first cell runs.
pub struct Document {
    pub format: Format,
    /// The folder of the document, in which its code runs.
    pub folder: PathBuf,
    pub text: Text,
    /// The number of edits so far.
    pub edits: u64,
    /// The Python for its cells.
    pub program: String,
}

/// The documents whose cells run. Each has a thread and a kernel of its own.
pub struct Notebooks {
    tell: Tell,
    open: HashMap<FileId, Notebook>,
    /// The threads that still end their kernels.
    closing: Vec<JoinHandle<()>>,
}

struct Notebook {
    jobs: Sender<Job>,
    thread: JoinHandle<()>,
}

impl Notebooks {
    pub fn new(tell: Tell) -> Self {
        Self { tell, open: HashMap::new(), closing: Vec::new() }
    }

    /// Opens a document whose cells begin to run.
    pub fn open(&mut self, file: FileId, document: impl FnOnce() -> Document) {
        self.open.entry(file).or_insert_with(|| {
            let (jobs, waiting) = channel();
            let desk = Desk::new(file, document(), jobs.clone(), self.tell.clone());
            Notebook { jobs, thread: thread::spawn(move || desk.live(&waiting)) }
        });
    }

    /// Hands a job to a document that is open here.
    pub fn send(&self, file: FileId, job: Job) {
        if let Some(notebook) = self.open.get(&file) {
            let _ = notebook.jobs.send(job);
        }
    }

    /// Takes the results of a document away and ends its kernel, without a wait.
    pub fn close(&mut self, file: FileId) {
        self.closing.retain(|thread| !thread.is_finished());
        if let Some(Notebook { jobs, thread }) = self.open.remove(&file) {
            let _ = jobs.send(Job::Close);
            self.closing.push(thread);
        }
    }
}

impl Drop for Notebooks {
    /// Waits until all kernels are gone, since none may live longer than the host.
    fn drop(&mut self) {
        let files: Vec<_> = self.open.keys().copied().collect();
        for file in files {
            self.close(file);
        }
        for thread in self.closing.drain(..) {
            let _ = thread.join();
        }
    }
}
