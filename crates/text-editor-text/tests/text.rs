use text_editor_text::{Change, Edit, Place, Text};

#[test]
fn a_line_has_no_line_end() {
    let text = Text::from("one\ntwo\n");
    assert_eq!(text.line_count(), 3);
    assert_eq!(text.line(0).as_deref(), Some("one"));
    assert_eq!(text.line(2).as_deref(), Some(""));
    assert_eq!(text.line(3), None);
}

#[test]
fn places_and_positions_agree() {
    let text = Text::from("aé\n🦀b");
    assert_eq!(text.place(4), Place { line: 1, column: 1 });
    assert_eq!(text.position(Place { line: 1, column: 1 }), 4);
    assert_eq!(text.position(Place { line: 0, column: 99 }), 2);
    assert_eq!(text.position(Place { line: 9, column: 0 }), 5);
}

#[test]
fn language_servers_count_in_utf16() {
    let text = Text::from("aé\n🦀b");
    assert_eq!(text.place_utf16(4), Place { line: 1, column: 2 });
    assert_eq!(text.position_utf16(Place { line: 1, column: 2 }), 4);
    assert_eq!(text.position_utf16(Place { line: 1, column: 99 }), 5);
}

#[test]
fn a_step_covers_what_a_reader_sees_as_one_character() {
    let text = Text::from("e\u{301}x\n👩‍🚀");
    assert_eq!(text.next_character(0), 2);
    assert_eq!(text.previous_character(2), 0);
    assert_eq!(text.next_character(3), 4);
    assert_eq!(text.next_character(4), text.len());
    assert_eq!(text.previous_character(text.len()), 4);
    assert_eq!(text.next_character(text.len()), text.len());
    assert_eq!(text.previous_character(0), 0);
}

#[test]
fn a_word_holds_the_underscore() {
    let text = Text::from("let my_name = 1;");
    assert_eq!(text.next_word(3), 11);
    assert_eq!(text.previous_word(11), 4);
    assert_eq!(text.previous_word(4), 0);
    assert_eq!(text.next_word(15), 16);
}

#[test]
fn a_word_holds_the_marks_of_its_letters() {
    let text = Text::from("e\u{301}tude\n हिन्दी.");
    assert_eq!(text.next_word(0), 6);
    assert_eq!(text.previous_word(6), 0);
    assert_eq!(text.next_word(6), text.len() - 1);
    assert_eq!(text.previous_word(text.len()), 8);
}

#[test]
fn a_position_has_its_bytes() {
    let text = Text::from("a\u{e9}\nb");
    assert_eq!([0, 1, 2, 3, 99].map(|position| text.byte(position)), [0, 1, 3, 4, 5]);
}

#[test]
fn a_copy_is_the_same_version_until_a_change() {
    let mut text = Text::from("one");
    let copy = text.clone();
    assert!(text.is_same_version(&copy));
    Change::new(vec![Edit::new(0..1, "")]).unwrap().apply(&mut text).unwrap();
    assert!(!text.is_same_version(&copy));
    assert!(!Text::from("one").is_same_version(&copy));
}
