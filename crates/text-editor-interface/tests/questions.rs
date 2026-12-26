use std::cell::RefCell;
use std::future::pending;

use text_editor_interface::{Answer, Choice, Form, FromPlugin, QuestionId, Questions, ToPlugin};
use tokio::join;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::yield_now;

const FIRST: QuestionId = QuestionId(1);

fn choice(name: &str) -> Choice {
    Choice { name: name.into(), ..Choice::default() }
}

fn text() -> Form {
    Form::Text { initial: String::new() }
}

fn typed(questions: &Questions, text: &str) {
    questions.receive(ToPlugin::Typed { question: FIRST, text: text.into() });
}

/// Lets the other futures of a test run until they wait.
async fn settle() {
    for _ in 0..8 {
        yield_now().await;
    }
}

fn answered(questions: &Questions, question: QuestionId, answer: Option<Answer>) {
    assert_eq!(questions.receive(ToPlugin::Answered { question, answer }), None);
}

fn next(messages: &mut UnboundedReceiver<FromPlugin>) -> Option<FromPlugin> {
    messages.try_recv().ok()
}

#[tokio::test]
async fn each_question_gets_its_own_answer() {
    let (sender, mut messages) = unbounded_channel();
    let questions = Questions::new(sender);
    let form = Form::Choice { choices: vec![choice("test"), choice("lint")] };
    let (task, name, ()) = join!(
        questions.ask("Task".into(), form.clone()),
        questions.ask("Name".into(), text()),
        async {
            answered(&questions, QuestionId(2), None);
            answered(&questions, FIRST, Some(Answer::Text("lint".into())));
        }
    );
    assert_eq!((task, name), (Some(Answer::Text("lint".into())), None));
    let ask = FromPlugin::Ask { question: FIRST, label: "Task".into(), form };
    assert_eq!(next(&mut messages), Some(ask));
    assert!(matches!(next(&mut messages), Some(FromPlugin::Ask { question: QuestionId(2), .. })));
    assert_eq!(next(&mut messages), None);
    assert_eq!(questions.receive(ToPlugin::Detached), Some(ToPlugin::Detached));
}

#[tokio::test]
async fn a_question_disappears_with_its_caller() {
    let (sender, mut messages) = unbounded_channel();
    let questions = Questions::new(sender);
    tokio::select! {
        biased;
        _ = questions.ask("Name".into(), text()) => unreachable!(),
        () = yield_now() => {}
    }
    assert!(matches!(next(&mut messages), Some(FromPlugin::Ask { .. })));
    assert_eq!(next(&mut messages), Some(FromPlugin::Withdraw { question: FIRST }));
    answered(&questions, FIRST, None);
}

#[tokio::test]
async fn a_new_text_replaces_the_search_for_the_old_one() {
    let (sender, mut messages) = unbounded_channel();
    let questions = Questions::new(sender);
    let texts = RefCell::new(Vec::new());
    let find = |text: String| {
        texts.borrow_mut().push(text.clone());
        async move {
            match &*text {
                "n" => pending().await,
                "?" => Err("No package has this name".into()),
                _ => Ok(vec![choice(&text)]),
            }
        }
    };
    let (name, ()) = join!(questions.search("Package".into(), find), async {
        for text in ["n", "nu", "?"] {
            typed(&questions, text);
            settle().await;
        }
        answered(&questions, FIRST, Some(Answer::Text("nu".into())));
    });
    assert_eq!(name, Some("nu".into()));
    assert_eq!(*texts.borrow(), ["n", "nu", "?"]);
    let ask = FromPlugin::Ask { question: FIRST, label: "Package".into(), form: Form::Search };
    assert_eq!(next(&mut messages), Some(ask));
    let found = |text: &str, choices, problem: &str| {
        let (text, problem) = (text.to_owned(), problem.to_owned());
        Some(FromPlugin::Found { question: FIRST, text, choices, problem })
    };
    assert_eq!(next(&mut messages), found("nu", vec![choice("nu")], ""));
    assert_eq!(next(&mut messages), found("?", Vec::new(), "No package has this name"));
    assert_eq!(next(&mut messages), None);
}

#[tokio::test]
async fn a_canceled_search_has_no_result() {
    let (sender, _messages) = unbounded_channel();
    let questions = Questions::new(sender);
    let find = |_| async { Ok(Vec::new()) };
    let (name, ()) = join!(questions.search("Package".into(), find), async {
        answered(&questions, FIRST, None);
    });
    assert_eq!(name, None);
}
