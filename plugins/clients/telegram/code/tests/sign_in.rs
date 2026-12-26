mod shared;

use std::collections::VecDeque;

use shared::{Computer, Fake, offline, secrets, with_calls};
use tokio::task::yield_now;
use wasm_plugin_telegram::messages::Question;
use wasm_plugin_telegram::telegram::{Connect, Failure};
use wasm_plugin_telegram::{Ask, Secrets};

/// A user with prepared answers.
struct User {
    answers: VecDeque<&'static str>,
    asked: Vec<Question>,
    heard: Vec<String>,
}

impl User {
    fn new(answers: &[&'static str]) -> Self {
        Self { answers: answers.iter().copied().collect(), asked: Vec::new(), heard: Vec::new() }
    }
}

impl Ask for User {
    async fn ask(&mut self, question: &Question) -> Option<String> {
        yield_now().await;
        self.asked.push(question.clone());
        self.answers.pop_front().map(str::to_owned)
    }

    fn say(&mut self, line: &str) {
        self.heard.push(line.into());
    }
}

const HASH: &str = "0123456789abcdef0123456789ABCDEF";
const HASH_KEPT: &str = "0123456789abcdef0123456789abcdef";

fn telegram(password: Option<&str>) -> Fake {
    let (fake, _) = Fake::new(vec![]);
    let mut world = fake.world.borrow_mut();
    world.code = "12345".into();
    world.password = password.map(str::to_owned);
    drop(world);
    fake
}

#[expect(clippy::unwrap_used, reason = "a test fails with a panic")]
fn kept(computer: &Computer) -> Secrets {
    Secrets::from_bytes(computer.secret.borrow().as_ref().unwrap()).unwrap()
}

async fn sign_in(fake: &Fake, computer: &Computer, user: &mut User) -> Result<(), String> {
    with_calls(computer, async |calls| wasm_plugin_telegram::sign_in(fake, calls, user).await).await
}

async fn sign_out(fake: &Fake, computer: &Computer) -> Result<(), Failure> {
    with_calls(computer, async |calls| wasm_plugin_telegram::sign_out(fake, calls).await).await
}

#[tokio::test(start_paused = true)]
async fn a_new_user_gives_an_identity_and_a_code() {
    let (fake, computer) = (telegram(None), Computer::default());
    let mut user = User::new(&["42", HASH, "+1 555 010 0199", "12345"]);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    let asked = [Question::ApiId, Question::ApiHash, Question::Phone, Question::Code];
    assert_eq!(user.asked, asked);
    assert_eq!(user.heard.last().unwrap(), "You are signed in.");
    assert_eq!(fake.calls(), ["code for +15550100199"]);
    let kept = kept(&computer);
    assert_eq!((kept.identity.api_id, kept.identity.api_hash.as_str()), (42, HASH_KEPT));
    assert_eq!(kept.session, secrets().session);
}

#[tokio::test(start_paused = true)]
async fn an_answer_in_the_wrong_form_is_asked_for_again() {
    let (fake, computer) = (telegram(None), Computer::default());
    let answers = ["my id", "-3", "42", "short", HASH, "555", "+15550100199", "abc", "12345"];
    let mut user = User::new(&answers);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    assert!(computer.has_secrets());
}

#[tokio::test(start_paused = true)]
async fn a_password_comes_after_the_code_and_can_be_wrong_at_first() {
    let (fake, computer) = (telegram(Some(" cat ")), Computer::default());
    let mut user = User::new(&["42", HASH, "+15550100199", "11111", "12345", "cat", " cat \n"]);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    let password = Question::Password { hint: Some("a pet".into()) };
    assert_eq!(user.asked[4..], [Question::Code, password.clone(), password]);
    assert!(computer.has_secrets());
}

#[tokio::test(start_paused = true)]
async fn three_wrong_codes_end_the_sign_in() {
    let (fake, computer) = (telegram(None), Computer::default());
    let mut user = User::new(&["42", HASH, "+15550100199", "1", "2", "3", "12345"]);
    let error = sign_in(&fake, &computer, &mut user).await.unwrap_err();
    assert!(error.starts_with("You are not signed in"), "{error}");
    assert!(!computer.has_secrets());
}

#[tokio::test(start_paused = true)]
async fn who_is_signed_in_is_not_asked_again() {
    let mut user = User::new(&[]);
    let (fake, computer) = (telegram(None), Computer::with_secrets());
    sign_in(&fake, &computer, &mut user).await.unwrap();
    assert_eq!(user.heard, ["You are signed in already."]);
}

#[tokio::test(start_paused = true)]
async fn the_identity_stays_when_telegram_ended_the_session() {
    let (fake, computer) = (telegram(None), Computer::with_secrets());
    fake.world.borrow_mut().is_signed_in = false;
    let mut user = User::new(&["+15550100199", "12345"]);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    assert_eq!(user.asked, [Question::Phone, Question::Code]);
    assert_eq!(kept(&computer).identity, secrets().identity);
}

#[tokio::test(start_paused = true)]
async fn an_entry_that_nobody_can_use_does_not_stop_a_sign_in() {
    let (fake, computer) = (telegram(None), Computer::with_secrets());
    fake.fail("connect", Failure::SignedOut);
    let mut user = User::new(&["+15550100199", "12345"]);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    assert_eq!(user.heard.last().unwrap(), "You are signed in.");

    computer.secret.replace(Some(b"other".to_vec()));
    let mut user = User::new(&["42", HASH, "+15550100199", "12345"]);
    sign_in(&fake, &computer, &mut user).await.unwrap();
    assert!(user.heard[0].contains("on another device"), "{:?}", user.heard);
    assert_eq!(kept(&computer).identity.api_id, 42);
}

#[tokio::test(start_paused = true)]
async fn a_key_without_a_safe_place_is_ended_at_once() {
    let fake = telegram(None);
    let computer = Computer::default();
    computer.full.set(Some("The store is closed"));
    let mut user = User::new(&["42", HASH, "+15550100199", "12345"]);
    let error = sign_in(&fake, &computer, &mut user).await.unwrap_err();
    assert_eq!(error, "The store is closed. You are signed out again.");
    assert_eq!(fake.calls().last().unwrap(), "sign out");
}

#[tokio::test(start_paused = true)]
async fn no_answer_of_the_user_is_in_an_error() {
    let secret = "correct horse";
    for call in ["ask_for_code", "enter_code", "enter_password"] {
        let (fake, computer) = (telegram(Some(secret)), Computer::default());
        fake.fail(call, offline());
        let mut user = User::new(&["42", HASH, "+15550100199", "12345", secret]);
        let error = sign_in(&fake, &computer, &mut user).await.unwrap_err();
        let said = user.heard.join("\n") + &error;
        for answer in [HASH, HASH_KEPT, "15550100199", "12345", secret] {
            assert!(!said.contains(answer), "{call}: {said}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_sign_out_ends_the_session_and_deletes_the_secrets() {
    let (fake, computer) = (telegram(None), Computer::with_secrets());
    let telegram = fake.connect(&secrets().identity, Some(&secrets().session)).unwrap();
    sign_out(&telegram, &computer).await.unwrap();
    assert!(!computer.has_secrets());
    assert_eq!(fake.calls(), ["sign out"]);
}

#[tokio::test(start_paused = true)]
async fn without_a_connection_the_key_stays_for_a_later_sign_out() {
    let (fake, computer) = (telegram(None), Computer::with_secrets());
    fake.fail("sign_out", offline());
    assert_eq!(sign_out(&fake, &computer).await, Err(offline()));
    assert!(computer.has_secrets());
    fake.fail("sign_out", Failure::SignedOut);
    sign_out(&fake, &computer).await.unwrap();
    assert!(!computer.has_secrets());
}
