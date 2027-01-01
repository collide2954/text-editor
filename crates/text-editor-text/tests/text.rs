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
fn each_position_in_an_emoji_belongs_to_its_start() {
    let text = Text::from("x\n\u{1f469}\u{200d}\u{1f4bb}a\u{1f1e9}\u{1f1ea}\u{1f1eb}\u{1f1f7}\n");
    let starts: Vec<_> = (0..=text.len()).map(|at| text.character_start(at)).collect();
    assert_eq!(starts, [0, 1, 2, 2, 2, 5, 6, 6, 8, 8, 10, 11]);
}

#[test]
fn a_cluster_has_an_index_in_its_line() {
    // A family of three characters, a letter with an accent of its own, and an empty line.
    let text = Text::from("ab\n\u{1f469}\u{200d}\u{1f680}e\u{301}x\n\n");
    assert_eq!(
        [0, 2, 3, 4, 5, 6, 7, 8, 9, 10].map(|at| text.cluster(at)),
        [0, 2, 0, 0, 0, 1, 1, 2, 3, 0]
    );
    assert_eq!([0, 1, 2, 3, 9].map(|index| text.cluster_start(1, index)), [3, 6, 8, 9, 9]);
    assert_eq!([0, 1, 2, usize::MAX].map(|index| text.cluster_start(0, index)), [0, 1, 2, 2]);
    assert_eq!([2, 3, 9].map(|line| text.cluster_start(line, 1)), [10, 11, 11]);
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

/// In Japanese, the ending of a word follows its Chinese characters.
#[test]
fn a_word_ends_at_another_script() {
    for (text, ends) in [
        ("end漢字 end", vec![3, 5, 9]),
        ("日本語を話す人", vec![4, 6, 7]),
        ("漢字テストです", vec![5, 7]),
        ("PC방 a1я_é", vec![2, 3, 9]),
    ] {
        let text = Text::from(text);
        let next = |at: &usize| Some(text.next_word(*at)).filter(|next| next > at);
        let found: Vec<_> = std::iter::successors(next(&0), next).collect();
        assert_eq!(found, ends, "{text}");
        let previous = |at: &usize| Some(text.previous_word(*at)).filter(|next| next < at);
        let starts: Vec<_> = std::iter::successors(previous(&text.len()), previous).collect();
        // A space is between two words, or nothing.
        let after: Vec<_> = starts.iter().rev().map(|start| text.next_word(*start)).collect();
        assert_eq!(after, ends, "{text} {starts:?}");
    }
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
