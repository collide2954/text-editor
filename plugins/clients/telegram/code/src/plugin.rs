use std::rc::Rc;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::clock::Clock;
use text_editor_interface::{Calls, FromPlugin, ToPlugin};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::chats::Chats;
use crate::serve::serve;
use crate::telegram::Connect;

/// Runs the plugin until the user ends it, or until it has neither a window nor a session. The client
/// starts with the first command that needs it.
pub async fn run(
    connect: &impl Connect,
    clock: &Clock,
    mut messages: UnboundedReceiver<ToPlugin>,
    editor: UnboundedSender<FromPlugin>,
) {
    let calls = Rc::new(Calls::new(editor.clone()));
    let mut chats = Chats::new(editor, Rc::clone(&calls));
    let (tell, mut news) = unbounded_channel();
    // There is at most one client.
    let mut client = FuturesUnordered::new();
    loop {
        select! {
            biased;
            Some(one) = news.recv() => chats.receive(one),
            message = messages.recv() => {
                let Some(message) = message else { return };
                let Some(message) = calls.receive(message) else { continue };
                if let ToPlugin::Attached { zone, .. } = &message {
                    clock.set_zone(zone);
                }
                chats.hear(message);
            }
            Some(()) = client.next() => {
                while let Ok(one) = news.try_recv() {
                    chats.receive(one);
                }
                chats.lose_client();
            }
        }
        if let Some(requests) = chats.start_client() {
            let tell = tell.clone();
            let tell = move |message| drop(tell.send(message));
            client.push(serve(connect, clock, &calls, requests, tell));
        }
        if chats.is_over() {
            return;
        }
    }
}
