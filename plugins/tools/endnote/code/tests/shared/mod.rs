#![allow(dead_code, reason = "each test program uses a part of it")]

pub mod window;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::future::ready;
use std::path::Path;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use text_editor_interface::path;
use wasm_plugin_endnote::Files;

/// Returns the result of a function that never waits, because its files are in the memory.
pub fn now<T>(work: impl Future<Output = T>) -> T {
    match pin!(work).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("the work waits"),
    }
}

/// Returns a sample from the folder `library`.
pub fn sample(name: &str) -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library").join(name)).unwrap()
}

/// Files in the memory by their full path.
#[derive(Default)]
pub struct Memory {
    pub files: RefCell<BTreeMap<String, Vec<u8>>>,
    /// The number of calls of [`Files::part`].
    pub reads: RefCell<usize>,
}

impl Memory {
    pub fn with(self, path: &str, content: impl Into<Vec<u8>>) -> Self {
        self.files.borrow_mut().insert(path.into(), content.into());
        self
    }

    /// Adds samples to the folder `/l`.
    pub fn samples(names: &[&str]) -> Self {
        let add = |all: Self, name: &&str| all.with(&format!("/l/{name}"), sample(name));
        names.iter().fold(Self::default(), add)
    }

    pub fn change(&self, path: &str, change: impl FnOnce(&mut Vec<u8>)) {
        change(self.files.borrow_mut().get_mut(path).unwrap());
    }
}

impl Files for Memory {
    fn part(
        &self,
        path: &str,
        start: u64,
        length: u32,
    ) -> impl Future<Output = Result<Vec<u8>, String>> {
        *self.reads.borrow_mut() += 1;
        let files = self.files.borrow();
        let content = files.get(path).ok_or_else(|| format!("{path} does not exist"));
        ready(content.map(|content| {
            let start = usize::try_from(start).unwrap().min(content.len());
            let end = content.len().min(start + usize::try_from(length).unwrap());
            content[start..end].to_vec()
        }))
    }

    fn names(&self, folder: &str) -> impl Future<Output = Result<Vec<String>, String>> {
        let files = self.files.borrow();
        let mut names: Vec<String> = Vec::new();
        for file in files.keys() {
            let mut child = file.as_str();
            // The entry of the folder that has the file.
            while let Some(parent) = path::parent(child) {
                if parent == folder {
                    names.push(path::name(child).to_owned());
                    break;
                }
                child = parent;
            }
        }
        names.dedup();
        ready(if names.is_empty() { Err(format!("{folder} does not exist")) } else { Ok(names) })
    }
}
