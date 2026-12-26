//! Requests that several language servers of a file answer together.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::mpsc::channel;
use std::thread;

use text_editor_protocol::{Answer, FileId, FromHost, Problem};

use crate::later::Later;
use crate::server::{Job, Question, Server};

/// Requests the code actions of each server, and replies with all of them in one list.
pub fn ask_for_actions<'a>(
    servers: impl Iterator<Item = &'a Server>,
    id: FileId,
    range: &Range<usize>,
    later: Later,
) {
    let (sender, replies) = channel();
    for (index, server) in (0..).zip(servers) {
        let own = Later::new(index, sender.clone());
        server.send(Job::Ask(id, Question::Actions(range.clone()), own));
    }
    drop(sender);
    // Each server answers from its own thread, and a slow one must not hold back the host.
    thread::spawn(move || {
        let results = replies.into_iter().filter_map(|reply| match reply {
            FromHost::Reply(reply) => Some((reply.id, reply.result)),
            FromHost::Event(_) => None,
        });
        let results: BTreeMap<_, _> = results.collect();
        let (mut all, mut problem) = (None, Problem::NoServer);
        for result in results.into_values() {
            match result {
                Ok(Answer::Actions(actions)) => all.get_or_insert_with(Vec::new).extend(actions),
                Ok(_) => {}
                Err(other) => problem = other,
            }
        }
        later.answer(all.ok_or(problem).map(|mut actions| {
            actions.sort_by_key(|action| action.kind);
            Answer::Actions(actions)
        }));
    });
}
