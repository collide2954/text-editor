use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use text_editor_interface::{Calls, FromPlugin, ToPlugin};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until};

use crate::address::Filter;
use crate::client::Client;
use crate::editor::{Connections, Files, Values};
use crate::engine::Engine;
use crate::real::Sockets;
use crate::saved::Choices;
use crate::shared::Settings;
use crate::surroundings::{Keep as _, Net as _};
use crate::views::Views;

/// The time between two updates of the numbers in a visible view.
const UPDATE: Duration = Duration::from_secs(1);

/// Runs the plugin with the network of this computer.
pub async fn run(messages: UnboundedReceiver<ToPlugin>, editor: UnboundedSender<FromPlugin>) {
    serve(Settings::default(), messages, editor).await;
}

/// Runs the plugin until the user ends it, or until it has neither a window nor a running torrent.
/// The choices of the user replace a part of the settings.
pub async fn serve(
    settings: Settings,
    mut messages: UnboundedReceiver<ToPlugin>,
    editor: UnboundedSender<FromPlugin>,
) {
    let calls = Rc::new(Calls::new(editor.clone()));
    let connections = Rc::new(Connections::new(Rc::clone(&calls)));
    let (files, values) = (Files::new(Rc::clone(&calls)), Values(Rc::clone(&calls)));
    let sort = |message| connections.receive(calls.receive(message)?);

    // The first commands wait until the torrents of the last start are known.
    let mut waiting = Vec::new();
    let start = async {
        let choices = values.load(Choices::NAME).await;
        let choices = choices.and_then(|saved| Choices::read(&saved)).unwrap_or_default();
        let sockets = Sockets::open().await.with(Rc::clone(&connections));
        let filter = Filter { is_local_allowed: sockets.is_local_allowed().await };
        let random = fastrand::Rng::new();
        let client = Client::new(choices.apply(settings), filter, sockets.port(), random);
        let engine = Engine::new(client);
        engine.restore(&values).await;
        (engine, sockets, choices)
    };
    let (engine, sockets, choices) = {
        let mut start = pin!(start);
        loop {
            select! {
                biased;
                message = messages.recv() => {
                    let Some(message) = message else { return };
                    waiting.extend(sort(message));
                }
                ready = &mut start => break ready,
            }
        }
    };
    let mut views = Views::new(&engine, Rc::clone(&calls), editor, choices);
    for message in waiting {
        views.hear(message);
    }

    let (tell, mut news) = unbounded_channel();
    let mut work = pin!(engine.run(&sockets, &files, &values, |report| drop(tell.send(report))));
    let (mut is_ending, mut next) = (false, Instant::now());
    loop {
        let is_live = views.is_live();
        select! {
            biased;
            message = messages.recv() => {
                let Some(message) = message else { return };
                if let Some(message) = sort(message) {
                    views.hear(message);
                }
            }
            Some(report) = news.recv() => views.receive(report),
            done = views.task() => views.end_task(done),
            () = &mut work => return,
            () = sleep_until(next), if is_live => {
                views.refresh();
                next = Instant::now() + UPDATE;
            }
        }
        // The first message is always about a window.
        if views.is_over() && !is_ending {
            is_ending = true;
            engine.end();
        }
    }
}
