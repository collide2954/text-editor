mod shared;

use proptest::prelude::*;
use shared::{NOW, anna, clock, dialog, from, group, own};
use wasm_plugin_telegram::messages::{Chat, ChatId, Content, MessageId};
use wasm_plugin_telegram::telegram::{Dialog, Listing, Message, Muted, News, Reaction, Whom};
use wasm_plugin_telegram::{Account, Told};

fn account(dialogs: Vec<Dialog>) -> Account {
    let mut account = Account::default();
    assert_eq!(account.load(Listing { dialogs, muted: Muted::default() }), []);
    account
}

/// Returns the names in the list, each with its number of unread messages and its mute.
fn list(account: &Account) -> Vec<String> {
    let chats = account.chats(&clock()).into_iter();
    let line = |chat: Chat| {
        format!("{} {}{}", chat.name, chat.unread, if chat.is_muted { " muted" } else { "" })
    };
    chats.map(line).collect()
}

#[test]
fn pinned_chats_come_first_and_the_archive_last() {
    let mut old = dialog(4, "Old", 10);
    old.is_archived = true;
    let mut pinned = [dialog(1, "Pin 1", 5), dialog(2, "Pin 2", 90)];
    for dialog in &mut pinned {
        dialog.is_pinned = true;
    }
    let [first, second] = pinned;
    let dialogs = vec![first, second, dialog(3, "Early", 20), old, dialog(5, "Late", 30)];
    let mut account = account(dialogs);
    assert_eq!(list(&account), ["Pin 1 0", "Pin 2 0", "Late 0", "Early 0", "Old 0"]);
    account.hear(News::Message { chat: ChatId(3), message: from("Early", 40) });
    assert_eq!(list(&account), ["Pin 1 0", "Pin 2 0", "Early 1", "Late 0", "Old 0"]);
}

#[test]
fn a_message_of_the_user_is_not_new() {
    let mut account = account(vec![anna(5)]);
    let told = account.hear(News::Message { chat: ChatId(1), message: own(6) });
    assert_eq!(told, [Told::Message(ChatId(1), own(6))]);
    assert_eq!(list(&account), ["Anna 0"]);
}

#[test]
fn a_message_that_the_list_already_counts_is_not_counted_again() {
    let mut account = account(vec![Dialog { unread: 2, read_up_to: MessageId(3), ..anna(5) }]);
    for _ in 0..2 {
        account.hear(News::Message { chat: ChatId(1), message: from("Anna", 5) });
        account.hear(News::Message { chat: ChatId(1), message: from("Anna", 6) });
    }
    assert_eq!(list(&account), ["Anna 3"]);
}

#[test]
fn a_chat_is_read_up_to_the_message_that_the_pane_shows() {
    let chat = ChatId(1);
    let mut account = account(vec![Dialog { unread: 3, read_up_to: MessageId(2), ..anna(5) }]);
    account.open(chat);
    account.read(chat, &[2, 3, 4, 5].map(|id| from("Anna", id)));
    assert!(!account.is_news(chat, MessageId(2)));
    assert!(account.is_news(chat, MessageId(4)));
    account.see(chat, MessageId(4));
    assert_eq!(list(&account), ["Anna 1"]);
    account.see(chat, MessageId(3));
    assert_eq!(list(&account), ["Anna 1"]);
    account.see(chat, MessageId(5));
    assert_eq!(list(&account), ["Anna 0"]);
    assert!(!account.is_news(chat, MessageId(6)));
}

#[test]
fn another_device_can_read_a_chat() {
    let mut account = account(vec![Dialog { unread: 4, read_up_to: MessageId(1), ..anna(5) }]);
    account.hear(News::Read { chat: ChatId(1), up_to: MessageId(3), unread: 2 });
    assert_eq!(list(&account), ["Anna 2"]);
    account.hear(News::Read { chat: ChatId(1), up_to: MessageId(2), unread: 3 });
    assert_eq!(list(&account), ["Anna 2"]);
}

#[test]
fn a_deleted_message_is_not_new_any_more() {
    let mut account = account(vec![anna(5), group(-2, "Team", 5)]);
    for chat in [1, -2].map(ChatId) {
        account.open(chat);
        account.read(chat, &[from("Anna", 5)]);
    }
    account.hear(News::Message { chat: ChatId(1), message: from("Anna", 6) });
    account.hear(News::Message { chat: ChatId(-2), message: from("Ben", 6) });
    // The group numbers its own messages, so the first deletion does not apply to it.
    let told = account.hear(News::Deleted { chat: None, messages: vec![MessageId(6)] });
    assert_eq!(told, [Told::Deleted(ChatId(1), vec![MessageId(6)])]);
    assert_eq!(list(&account), ["Anna 0", "Team 1"]);
    let last = account.chats(&clock())[0].last.clone();
    assert_eq!(last.map(|last| last.id), Some(MessageId(5)));
    let news = News::Deleted { chat: Some(ChatId(-2)), messages: vec![MessageId(6)] };
    assert_eq!(account.hear(news).len(), 1);
    assert_eq!(list(&account), ["Anna 0", "Team 0"]);
}

#[test]
fn a_changed_message_keeps_its_place() {
    let mut account = account(vec![anna(5)]);
    let edited = Message { text: "new".into(), content: Content::Text, ..from("Anna", 5) };
    let told = account.hear(News::Edited { chat: ChatId(1), message: edited.clone() });
    assert_eq!(told, [Told::Message(ChatId(1), edited)]);
    let chats = account.chats(&clock());
    assert_eq!(chats[0].last.as_ref().map(|last| last.text.as_str()), Some("new"));
    assert_eq!(chats[0].unread, 0);
}

#[test]
fn reactions_keep_whether_the_user_is_among_them() {
    let mut account = account(vec![anna(5)]);
    account.open(ChatId(1));
    let reaction = |count, is_own| vec![Reaction { emoji: "\u{1f44d}".into(), count, is_own }];
    account.read(ChatId(1), &[from("Anna", 4), from("Anna", 5)]);
    let mut react = |message, reactions| {
        let message = MessageId(message);
        account.hear(News::Reactions { chat: ChatId(1), message, reactions })
    };
    let told = |message, reactions| [Told::Reactions(ChatId(1), MessageId(message), reactions)];
    assert_eq!(react(4, reaction(1, Some(true))), told(4, reaction(1, Some(true))));
    assert_eq!(react(4, reaction(2, None)), told(4, reaction(2, Some(true))));
    assert_eq!(react(5, reaction(1, None)), told(5, reaction(1, None)));
    assert_eq!(react(3, reaction(1, None)), [], "the window does not have this message");
    let edited = Message { reactions: reaction(3, None), ..from("Anna", 4) };
    let told = account.hear(News::Edited { chat: ChatId(1), message: edited });
    let [Told::Message(_, message)] = &told[..] else { panic!("{told:?}") };
    assert_eq!(message.reactions, reaction(3, Some(true)));
    let last = account.chats(&clock())[0].last.clone().unwrap();
    assert!(last.reactions[0].count == 1 && !last.reactions[0].is_own);
}

#[test]
fn a_chat_is_muted_by_itself_or_with_all_of_its_kind() {
    let mut account = account(vec![anna(9), group(-2, "Team", 5)]);
    let mut mute = |whom, until| account.hear(News::Muted { whom, until });
    mute(Whom::Groups, Some(NOW + 60));
    mute(Whom::Chat(ChatId(1)), Some(NOW));
    assert_eq!(list(&account), ["Anna 0", "Team 0 muted"]);
    let mut mute = |whom, until| account.hear(News::Muted { whom, until });
    mute(Whom::Chat(ChatId(-2)), Some(0));
    mute(Whom::Chat(ChatId(1)), Some(i64::from(i32::MAX)));
    assert_eq!(list(&account), ["Anna 0 muted", "Team 0"]);
    account.hear(News::Muted { whom: Whom::Chat(ChatId(-2)), until: None });
    assert_eq!(list(&account), ["Anna 0 muted", "Team 0 muted"]);
}

#[test]
fn the_list_changes_when_a_silence_ends_and_at_midnight() {
    let mut account = account(vec![anna(5)]);
    let midnight = clock().tomorrow();
    assert_eq!(account.next_change(&clock()), midnight);
    account.hear(News::Muted { whom: Whom::Chat(ChatId(1)), until: Some(NOW + 60) });
    assert_eq!(account.next_change(&clock()), NOW + 60);
    account.hear(News::Muted { whom: Whom::Chat(ChatId(1)), until: Some(NOW - 60) });
    assert_eq!(account.next_change(&clock()), midnight);
}

#[test]
fn a_stranger_asks_for_a_new_list_only_once() {
    let mut account = account(vec![]);
    let news = News::Message { chat: ChatId(7), message: from("News", 1) };
    assert_eq!(account.hear(news.clone()), [Told::Stranger]);
    account.ignore(ChatId(7));
    assert_eq!(account.hear(news.clone()), []);
    let listing = Listing { dialogs: vec![dialog(7, "New", 1)], muted: Muted::default() };
    account.load(listing);
    assert_eq!(account.hear(news).len(), 1);
}

#[test]
fn a_chat_with_a_gap_is_outdated_after_a_new_list() {
    let mut account = account(vec![anna(5), dialog(2, "Ben", 4), dialog(3, "Eve", 3)]);
    for (chat, id) in [(1, 5), (2, 4)] {
        account.open(ChatId(chat));
        account.read(ChatId(chat), &[from("a", id)]);
    }
    let dialogs = vec![anna(8), dialog(2, "Ben", 4), dialog(3, "Eve", 9)];
    let outdated = account.load(Listing { dialogs, muted: Muted::default() });
    assert_eq!(outdated, [ChatId(1)]);
}

#[test]
fn a_chat_whose_messages_are_on_their_way_is_not_outdated() {
    let mut account = account(vec![anna(5)]);
    account.open(ChatId(1));
    let listing = Listing { dialogs: vec![anna(8)], muted: Muted::default() };
    assert_eq!(account.load(listing), []);
    account.read(ChatId(1), &[from("Anna", 8)]);
    let news = News::Deleted { chat: None, messages: vec![MessageId(8)] };
    assert_eq!(account.hear(news), [Told::Deleted(ChatId(1), vec![MessageId(8)])]);
}

#[derive(Clone, Debug)]
enum Step {
    Message { is_own: bool },
    Repeat,
    Delete(usize),
    See(usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        any::<bool>().prop_map(|is_own| Step::Message { is_own }),
        Just(Step::Repeat),
        (0..20_usize).prop_map(Step::Delete),
        (0..20_usize).prop_map(Step::See),
    ]
}

proptest! {
    /// The number of unread messages is equal to a simple count over all messages.
    #[test]
    fn the_count_of_new_messages_is_right(steps in prop::collection::vec(step(), 0..40)) {
        let chat = ChatId(1);
        let mut account = account(vec![Dialog { last: None, read_up_to: MessageId(0), ..anna(1) }]);
        account.open(chat);
        let mut all: Vec<(i32, bool)> = Vec::new();
        let (mut next, mut seen) = (1, 0);
        for step in steps {
            match step {
                Step::Message { is_own } => {
                    let message = if is_own { own(next) } else { from("Anna", next) };
                    account.hear(News::Message { chat, message });
                    all.push((next, is_own));
                    next += 1;
                }
                Step::Repeat => {
                    if let Some(&(id, is_own)) = all.last() {
                        let message = if is_own { own(id) } else { from("Anna", id) };
                        account.hear(News::Message { chat, message });
                    }
                }
                Step::Delete(index) if index < all.len() => {
                    let (id, _) = all.remove(index);
                    account.hear(News::Deleted { chat: None, messages: vec![MessageId(id)] });
                }
                Step::See(index) if index < all.len() => {
                    let up_to = MessageId(all[index].0);
                    if account.is_news(chat, up_to) {
                        account.see(chat, up_to);
                        seen = seen.max(up_to.0);
                    }
                }
                Step::Delete(_) | Step::See(_) => {}
            }
            let new = all.iter().filter(|(id, is_own)| !is_own && *id > seen).count();
            prop_assert_eq!(account.chats(&clock())[0].unread as usize, new);
        }
    }
}
