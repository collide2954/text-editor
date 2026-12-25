#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_window::{Command, Effect, PluginJob, PluginNews, Theme, ThemeFile};

fn theme(id: &str, gap: u8) -> Theme {
    let text = include_str!("../../../plugins/adwaita/theme.toml");
    let mut file = ThemeFile::read(text).unwrap();
    file.space.gap = gap;
    Theme { id: id.into(), name: id.to_uppercase(), file }
}

/// A session with the prompt of `select-theme` and two installed themes.
fn with_prompt(own: Option<Theme>) -> Session {
    let mut session = Session::new();
    session.editor.set_theme(own);
    let effects = session.editor.run(Command::SelectTheme);
    assert!(matches!(effects[..], [Effect::Plugins(PluginJob::Themes)]));
    let themes = vec![theme("adwaita", 6), theme("other", 2)];
    session.editor.hear_plugins(PluginNews::Themes(themes));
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
        let news = PluginNews::Active { plugins: Vec::new(), themes, message: String::new() };
        session.editor.hear_plugins(news);
        session.editor.theme().map(|theme| theme.file.space.gap)
    };
    assert_eq!(hear(vec![theme("adwaita", 4), theme("other", 2)]), Some(4));
    assert_eq!(hear(vec![theme("other", 2)]), None);
}
