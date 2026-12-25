mod shared;

use std::sync::Arc;

use shared::{Fake, Memory, anna, clock, dialog, group, offline};
use text_editor_telegram::telegram::{Dialog, Failure};
use text_editor_telegram::{Kept, check, leave};

fn three() -> Fake {
    let anna = Dialog { unread: 2, ..anna(5) };
    let team = Dialog { unread: 4, muted_until: Some(i64::MAX), ..group(-2, "Team", 6) };
    Fake::new(vec![anna, dialog(3, "Ben", 4), team]).0
}

#[tokio::test(start_paused = true)]
async fn the_check_says_only_how_many_chats_there_are() {
    let fake = three();
    let line = check(&fake, &Memory::full(), &clock()).await.unwrap();
    assert_eq!(line, "Signed in. 3 chats, 1 muted, 1 with new messages that is not muted.");
    assert_eq!(fake.calls(), <[String; 0]>::default());
}

#[tokio::test(start_paused = true)]
async fn the_check_says_why_it_fails() {
    let fake = three();
    let empty = Arc::new(Memory::default());
    assert_eq!(check(&fake, &empty, &clock()).await.unwrap_err(), "Nobody is signed in");
    fake.fail("list", offline());
    let error = check(&fake, &Memory::full(), &clock()).await.unwrap_err();
    assert_eq!(error, "There is no connection to Telegram: the cable is out");
}

#[tokio::test(start_paused = true)]
async fn leaving_ends_the_session_and_deletes_the_secrets() {
    let (fake, vault) = (three(), Memory::full());
    assert_eq!(leave(&fake, &vault).await.unwrap(), "You are signed out.");
    assert_eq!(fake.calls(), ["sign out"]);
    assert_eq!(*vault.kept.lock().unwrap(), Kept::Nothing);
    assert_eq!(leave(&fake, &vault).await.unwrap(), "Nobody is signed in.");
}

#[tokio::test(start_paused = true)]
async fn without_a_connection_the_secrets_stay() {
    let (fake, vault) = (three(), Memory::full());
    fake.fail("sign_out", offline());
    leave(&fake, &vault).await.unwrap_err();
    assert!(vault.has_secrets());
}

#[tokio::test(start_paused = true)]
async fn leaving_deletes_an_entry_that_nobody_can_use() {
    let (fake, vault) = (three(), Memory::full());
    fake.fail("connect", Failure::SignedOut);
    assert_eq!(leave(&fake, &vault).await.unwrap(), "You are signed out.");
    assert!(!vault.has_secrets());

    *vault.kept.lock().unwrap() = Kept::Damaged;
    let line = leave(&fake, &vault).await.unwrap();
    assert!(line.contains("on another device"), "{line}");
    assert_eq!(*vault.kept.lock().unwrap(), Kept::Nothing);
}
