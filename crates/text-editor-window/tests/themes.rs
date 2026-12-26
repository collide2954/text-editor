#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{file, folder, item, line, lines, listing, show};
use text_editor_protocol::ItemKind;
use text_editor_window::{
    Command, Contents, Effect, Icon, PluginJob, PluginNews, Theme, ThemeFile,
};

fn theme(id: &str, gap: u8) -> Theme {
    let text = include_str!("../../../plugins/themes/adwaita/theme.toml");
    let mut file = ThemeFile::read(text).unwrap();
    file.space.gap = gap;
    Theme { id: id.into(), name: id.to_uppercase(), file }
}

/// A session with the prompt of `select-theme` and two installed themes.
fn with_prompt(own: Option<Theme>) -> Session {
    let mut session = Session::new();
    session.editor.set_theme(own);
    let effects = session.editor.run(Command::SelectTheme);
    assert!(matches!(effects[..], [Effect::Plugins(PluginJob::Contents)]));
    let themes = vec![theme("adwaita", 6), theme("other", 2)];
    session.editor.hear_plugins(PluginNews::Contents(Contents { themes, ..Contents::default() }));
    session
}

fn shown(session: &Session) -> Option<&str> {
    session.editor.theme().map(|theme| theme.id.as_str())
}

fn offers(session: &Session) -> Vec<String> {
    session.editor.offers().into_iter().map(|(name, _)| name).collect()
}

#[test]
fn the_window_shows_the_selected_theme_and_a_cancel_returns_to_the_old_one() {
    let mut session = with_prompt(None);
    assert_eq!(offers(&session), ["plain", "adwaita", "other"]);
    for expected in [None, Some("adwaita"), Some("other"), None, Some("adwaita")] {
        assert_eq!(shown(&session), expected);
        session.press("C-n");
    }
    session.press("C-g");
    assert_eq!(shown(&session), None);
    assert_eq!(session.effects, []);
}

#[test]
fn a_return_keeps_the_theme() {
    let mut session = with_prompt(None);
    for key in ["o", "t", "RET"] {
        session.press(key);
    }
    assert_eq!(shown(&session), Some("other"));
    let keep = |id: &str| Effect::Plugins(PluginJob::KeepTheme(Some(id.into())));
    assert_eq!(session.effects, [keep("other")]);
}

#[test]
fn the_prompt_starts_with_the_theme_of_the_window() {
    let mut session = with_prompt(Some(theme("other", 2)));
    assert_eq!(offers(&session), ["other", "plain", "adwaita"]);
    assert_eq!(shown(&session), Some("other"));
    // An input without a match shows the old theme.
    session.press("x");
    assert_eq!((offers(&session).len(), shown(&session)), (0, Some("other")));
    session.press("DEL");
    for key in ["p", "RET"] {
        session.press(key);
    }
    assert_eq!(shown(&session), None);
    assert_eq!(session.effects, [Effect::Plugins(PluginJob::KeepTheme(None))]);
}

#[test]
fn a_new_version_of_a_plugin_changes_its_theme_at_once() {
    let mut session = Session::new();
    session.editor.set_theme(Some(theme("adwaita", 6)));
    let mut hear = |themes| {
        let contents = Contents { themes, ..Contents::default() };
        let news = PluginNews::Active { plugins: Vec::new(), contents, message: String::new() };
        session.editor.hear_plugins(news);
        session.editor.theme().map(|theme| theme.file.space.gap)
    };
    assert_eq!(hear(vec![theme("adwaita", 4), theme("other", 2)]), Some(4));
    assert_eq!(hear(vec![theme("other", 2)]), None);
}

/// The icons of a listing, each with its cell.
fn icons(session: &mut Session, width: usize) -> Vec<(usize, Icon)> {
    let rows = session.editor.screen(20, width).rows;
    rows.iter().filter_map(|row| row.icon).map(|own| (own.cell, own.icon)).collect()
}

#[test]
fn a_theme_with_icons_shows_one_before_each_name() {
    let mut session = listing();
    let plain = lines(&mut session);
    assert_eq!(icons(&mut session, 60), []);
    session.editor.set_theme(Some(theme("adwaita", 6)));
    assert_eq!(
        lines(&mut session),
        [
            "  /home/work:",
            "     src/           Sep  9  2001",
            "     a.rs      700  Sep 12  2001",
            "     b9.rs       5  Sep 10  2001",
            "     b10.rs   2.0k  Sep 11  2001",
        ]
    );
    let code = (2, Icon::Code);
    assert_eq!(icons(&mut session, 60), [(2, Icon::Folder), code, code, code]);
    let rows = session.editor.screen(20, 60).rows;
    assert_eq!(rows[1].cursors, [5]);
    // A click on the icon or on the first letter moves the cursor to the name.
    for cell in [2, 5] {
        session.editor.click(2, cell, false);
        assert_eq!(session.editor.screen(20, 60).rows[2].cursors, [5]);
    }
    session.press("(");
    assert_eq!(lines(&mut session)[4], "  -rw-r--r-- 1 me us 2048 Sep 11  2001    b10.rs");
    assert_eq!(icons(&mut session, 60)[3], (39, Icon::Code));
    session.press("(");
    session.editor.set_theme(None);
    assert_eq!(lines(&mut session), plain);
}

#[test]
fn a_theme_without_icons_changes_no_listing() {
    let mut session = listing();
    let plain = lines(&mut session);
    let mut theme = theme("other", 6);
    theme.file.icons = false;
    session.editor.set_theme(Some(theme));
    assert_eq!(lines(&mut session), plain);
    assert_eq!(icons(&mut session, 60), []);
}

#[test]
fn a_link_has_the_icon_of_its_target() {
    let link = |target: &str, is_folder| ItemKind::Link { target: target.into(), is_folder };
    let mut session = Session::new();
    session.editor.set_theme(Some(theme("adwaita", 6)));
    let links =
        vec![item("a", link("/far/away.d", true), 8, 0), item("b", link("c/d.png", false), 8, 0)];
    show(&mut session, "/x", links);
    assert_eq!(icons(&mut session, 60), [(2, Icon::Folder), (2, Icon::Picture)]);
}

#[test]
fn icons_leave_room_for_the_names() {
    let mut session = Session::new();
    session.editor.set_theme(Some(theme("adwaita", 6)));
    show(
        &mut session,
        "/a",
        vec![file("a-long-name-for-a-file-in-a-folder.txt", 5, 0), folder("b")],
    );
    let mut row = |width| {
        session.editor.set_size(20, width);
        line(&session.editor.screen(20, width).rows[2])
    };
    assert_eq!(row(50), "     a-long-name-for-a-file-\u{2026}      5  Sep  9  2001");
    assert_eq!(row(20), "     a-long-name-fo\u{2026}");
    session.editor.set_size(20, 4);
    assert_eq!(icons(&mut session, 4), []);
}
