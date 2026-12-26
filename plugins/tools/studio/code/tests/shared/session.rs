//! A kernel in a thread, with a stand-in for the host.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use text_editor_interface::{Calls, Program};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::{LocalSet, spawn_local};
use wasm_plugin_studio::kernel::{End, Kernel, Output, Stop, Told};

use super::programs::Programs;

/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(60);

pub struct Session {
    /// Is there until the end of the test.
    pub kernel: Option<Kernel>,
    thread: Option<JoinHandle<()>>,
    pub told: Receiver<Told>,
}

impl Session {
    pub fn new(program: Program) -> Self {
        let (sender, told) = channel();
        let (own, kernel) = channel();
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
            let (messages, mut queue) = unbounded_channel();
            let calls = Rc::new(Calls::new(messages));
            let (plugin, mut replies) = unbounded_channel();
            let mut programs = Programs::new(plugin);
            let known = Rc::downgrade(&calls);
            let (kernel, work) = Kernel::start(calls, program, move |event| {
                let _ = sender.send(event);
            });
            own.send(kernel).unwrap();
            runtime.unwrap().block_on(LocalSet::new().run_until(async {
                let programs = spawn_local(async move {
                    while let Some(message) = queue.recv().await {
                        programs.receive(message).await;
                    }
                });
                spawn_local(async move {
                    while let Some(reply) = replies.recv().await {
                        if let Some(calls) = known.upgrade() {
                            calls.receive(reply);
                        }
                    }
                });
                work.await;
                programs.await.unwrap();
            }));
        });
        Self { kernel: kernel.recv().ok(), thread: Some(thread), told }
    }

    pub fn kernel(&self) -> &Kernel {
        self.kernel.as_ref().unwrap()
    }

    pub fn close(&mut self) {
        drop(self.kernel.take());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }

    pub fn next(&self) -> Told {
        self.told.recv_timeout(PATIENCE).unwrap()
    }

    /// Waits for the end of a run, and returns its last outputs.
    pub fn done(&self, number: u64) -> (Vec<Output>, End) {
        let mut last = Vec::new();
        loop {
            match self.next() {
                Told::Outputs(run, outputs) if run == number => last = outputs,
                Told::Done { run, end, .. } if run == number => return (last, end),
                Told::Stopped(stop) => panic!("{stop:?}"),
                _ => {}
            }
        }
    }

    pub fn run(&self, number: u64, code: &str) -> (Vec<Output>, End) {
        self.kernel().run(number, code);
        self.done(number)
    }

    /// Waits until a run has printed something.
    pub fn printed(&self, number: u64) {
        loop {
            match self.next() {
                Told::Outputs(run, _) if run == number => return,
                Told::Stopped(stop) => panic!("{stop:?}"),
                _ => {}
            }
        }
    }

    pub fn stopped(&self) -> Stop {
        loop {
            if let Told::Stopped(stop) = self.next() {
                return stop;
            }
        }
    }
}

impl Drop for Session {
    /// Ends the kernel, and shows what it told last, so that a failed test says more.
    fn drop(&mut self) {
        self.close();
        for event in self.told.try_iter() {
            println!("{event:?}");
        }
    }
}
