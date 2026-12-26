//! Tests of the whole plugin, from the commands of the user to a fake Telegram.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use shared::{Computer, Fake, anna, clock, from};
use text_editor_interface::{Answer, Form, FromPlugin, Place, QuestionId, ToPlugin, View, ViewId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use wasm_plugin_telegram::messages::ChatId;
use wasm_plugin_telegram::run;
use wasm_plugin_telegram::telegram::{Failure, News};

/// A window that keeps the views of the plugin.
struct Window {
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    views: BTreeMap<ViewId, View>,
    shown: Option<ViewId>,
}

impl Window {
    fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    fn attach(&self) {
        self.tell(ToPlugin::Attached { zone: "America/Chicago".into(), width: 60 });
    }

    /// Runs a command, with the cursor on the first line of the visible view.
    fn command(&self, command: &str, input: &str) {
        let place = self.shown.map(|view| {
            let view = &self.views[&view];
            let (item, has_input) = (view.lines[0].item, view.input.is_some());
            let input = has_input.then(|| input.to_owned());
            Place { view: view.id, line: 0, item, input, cursor: has_input.then_some(0) }
        });
        self.tell(ToPlugin::Run { command: command.into(), place });
    }

    /// Returns the next message that is not about a view. The test fails after a day without one.
    async fn next(&mut self) -> Option<FromPlugin> {
        loop {
            match timeout(Duration::from_hours(24), self.heard.recv()).await.unwrap()? {
                FromPlugin::Open(view) => drop(self.views.insert(view.id, view)),
                FromPlugin::Change { view, first, end, lines } => {
                    let view = self.views.get_mut(&view).unwrap();
                    view.lines.splice(first as usize..end as usize, lines);
                }
                FromPlugin::Status { view, status, .. } => {
                    self.views.get_mut(&view).unwrap().status = status;
                }
                FromPlugin::Show { view } => self.shown = Some(view),
                FromPlugin::Go { .. } | FromPlugin::Edit { .. } | FromPlugin::Unfinished(_) => {}
                message => return Some(message),
            }
        }
    }

    /// Returns the label and the form of the next question.
    async fn question(&mut self) -> (String, Form) {
        loop {
            match self.next().await.unwrap() {
                FromPlugin::Ask { label, form, .. } => return (label, form),
                FromPlugin::Say(_) => {}
                message => panic!("{message:?}"),
            }
        }
    }

    fn answer(&self, answer: Answer) {
        self.tell(ToPlugin::Answered { question: QuestionId(1), answer: Some(answer) });
    }

    async fn until(&mut self, wanted: &FromPlugin) {
        while self.next().await.as_ref() != Some(wanted) {}
    }

    /// Returns the texts of the visible view.
    fn lines(&self) -> Vec<String> {
        let texts = |view: &View| -> Vec<String> {
            let line = |line: &text_editor_interface::Line| {
                line.pieces.iter().map(|piece| piece.text.as_str()).collect::<Vec<_>>().join(" ")
            };
            view.lines.iter().map(line).collect()
        };
        self.shown.map(|view| texts(&self.views[&view])).unwrap()
    }
}

/// Runs the plugin and a window until the plugin ends.
async fn with(fake: &Fake, computer: &Computer, test: impl AsyncFnOnce(&mut Window)) {
    let (plugin, messages) = unbounded_channel();
    let (editor, calls) = unbounded_channel();
    let (other, heard) = unbounded_channel();
    let mut window = Window { plugin, heard, views: BTreeMap::new(), shown: None };
    let replies = window.plugin.clone();
    // The host drops its end with the plugin, and then the window hears that.
    let host = async move {
        let other = other;
        let reply = |message| drop(replies.send(message));
        computer.run(calls, reply, |message| drop(other.send(message))).await;
    };
    let clock = clock();
    let plugin = run(fake, &clock, messages, editor);
    let ((), (), ()) = tokio::join!(plugin, host, test(&mut window));
}

const SIGNED_IN: &str = "You are signed in to Telegram";

#[tokio::test(start_paused = true)]
async fn a_new_user_signs_in_and_sends_a_message() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().code = "12345".into();
    fake.world.borrow_mut().is_signed_in = false;
    fake.world.borrow_mut().messages.insert(ChatId(1), vec![from("Anna", 5)]);
    let computer = Computer::default();
    with(&fake, &computer, async |window| {
        window.attach();
        window.command("telegram", "");
        let text = || Form::Text { initial: String::new() };
        let hash = "0123456789abcdef0123456789abcdef";
        let answers = [
            ("`api_id`", text(), Answer::Text("42".into())),
            ("`api_hash`", Form::Hidden, Answer::Hidden(hash.into())),
            ("Phone", text(), Answer::Text("+1 555 010 0199".into())),
            ("Code", text(), Answer::Text("12345".into())),
        ];
        for (start, form, answer) in answers {
            let (label, asked) = window.question().await;
            assert!(label.starts_with(start), "{label}");
            assert_eq!(asked, form);
            window.answer(answer);
        }
        window.until(&FromPlugin::Say(SIGNED_IN.into())).await;
        assert!(computer.has_secrets());
        while window.lines().len() != 1 || window.views[&ViewId(1)].status != "Telegram" {
            timeout(Duration::from_secs(1), window.next()).await.unwrap_err();
        }
        // The time is in the zone of the window.
        assert_eq!(window.lines(), ["Anna 13:45 Message 5"]);

        window.command("telegram-open", "");
        timeout(Duration::from_secs(1), window.next()).await.unwrap_err();
        assert_eq!(window.lines(), ["Friday, 25 December 2026", "13:45 Anna Message 5"]);
        window.command("telegram-send", "hello");
        timeout(Duration::from_secs(1), window.next()).await.unwrap_err();
        assert_eq!(window.lines()[2], "13:45 You hello");
        window.command("telegram-disconnect", "");
        assert_eq!(window.next().await, None);
    })
    .await;
    assert_eq!(fake.calls(), ["code for +15550100199", "send to 1: hello"]);
}

#[tokio::test(start_paused = true)]
async fn the_connection_stays_without_a_window() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    let heard = RefCell::new(Vec::new());
    with(&fake, &Computer::with_secrets(), async |window| {
        window.attach();
        window.command("telegram", "");
        timeout(Duration::from_secs(1), window.next()).await.unwrap_err();
        window.tell(ToPlugin::Detached);
        let chat = ChatId(1);
        let message = from("Anna", 6);
        news.send(Ok(News::Message { chat, message })).unwrap();
        let next = timeout(Duration::from_hours(1), window.next()).await;
        heard.borrow_mut().extend(next.ok().flatten());
        window.attach();
        assert_eq!(window.next().await, Some(FromPlugin::Count(1)));
        window.command("telegram-disconnect", "");
        assert_eq!(window.next().await, None);
    })
    .await;
    assert_eq!(heard.into_inner(), [], "nothing is sent without a window");
}

#[tokio::test(start_paused = true)]
async fn a_failure_does_not_end_the_plugin() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    computer.locked.set(Some("The keyring is locked"));
    with(&fake, &computer, async |window| {
        window.attach();
        window.command("telegram", "");
        window.until(&FromPlugin::Say("The keyring is locked".into())).await;
        assert_eq!(window.lines(), ["The keyring is locked", "M-x telegram connects again"]);
        computer.locked.set(None);
        window.command("telegram", "");
        timeout(Duration::from_secs(1), window.next()).await.unwrap_err();
        assert_eq!(window.lines(), ["Anna 13:45 Message 5"]);
        // The user ends the session on another device. The plugin then ends with its window.
        news.send(Err(Failure::SignedOut)).unwrap();
        window.until(&FromPlugin::Say("You are signed out of Telegram".into())).await;
        window.tell(ToPlugin::Detached);
        assert_eq!(window.next().await, None);
    })
    .await;
}
