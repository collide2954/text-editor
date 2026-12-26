#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::sync::Arc;

use session::Session;
use session::listing::listing;
use text_editor_protocol::{Event, Fault, FileId, ServerId, ServerState, Service};
use text_editor_window::{
    Command, Contents, Effect, FileState, ModeField, ModeItem, ModeLine, ModeLineFile,
    ModeLinePlugin, ModeTone, PluginJob, PluginNews, ServerMark,
};

const FILE: &str = r#"
    about = "A bar for a test"
    left = [[{ field = "name" }]]
    right = []
    space = { height = 24, text = 12, gap = 18, near = 6 }
    bar = { active = "bar", idle = "idle-bar" }
"#;

fn plugin(id: &str) -> ModeLinePlugin {
    let file = Arc::new(ModeLineFile::read(FILE).unwrap());
    ModeLinePlugin { id: id.into(), name: id.to_uppercase(), file }
}

fn shown(session: &Session) -> Option<&str> {
    session.editor.mode_line().map(|own| own.id.as_str())
}

#[test]
fn the_window_shows_the_selected_mode_line_until_a_cancel() {
    let mut session = Session::new();
    let effects = session.editor.run(Command::SelectModeLine);
    assert!(matches!(effects[..], [Effect::Plugins(PluginJob::Contents)]));
    let mode_lines = vec![plugin("one"), plugin("two")];
    let contents = Contents { mode_lines, ..Contents::default() };
    session.editor.hear_plugins(PluginNews::Contents(contents));
    let offers = session.editor.offers();
    let names: Vec<_> = offers.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["plain", "one", "two"]);
    for expected in [None, Some("one"), Some("two"), None, Some("one")] {
        assert_eq!(shown(&session), expected);
        assert_eq!(session.editor.theme(), None);
        session.press("C-n");
    }
    session.press("C-g");
    assert_eq!((shown(&session), session.effects.len()), (None, 0));

    session.editor.run(Command::SelectModeLine);
    for key in ["t", "w", "RET"] {
        session.press(key);
    }
    assert_eq!(shown(&session), Some("two"));
    let keep = Effect::Plugins(PluginJob::KeepModeLine(Some("two".into())));
    assert_eq!(session.effects, [keep]);
}

#[test]
fn a_removed_plugin_takes_its_mode_line_with_it() {
    let mut session = Session::new();
    session.editor.set_mode_line(Some(plugin("one")));
    let mut hear = |mode_lines| {
        let contents = Contents { mode_lines, ..Contents::default() };
        let news = PluginNews::Active { plugins: Vec::new(), contents, message: String::new() };
        session.editor.hear_plugins(news);
        session.editor.mode_line().is_some()
    };
    assert!(hear(vec![plugin("one"), plugin("two")]));
    assert!(!hear(vec![plugin("two")]));
}

/// The visible text of a field and its tone.
fn field(mode: &ModeLine, field: ModeField, text: &str) -> Vec<(String, ModeTone)> {
    let text = (!text.is_empty()).then(|| text.to_owned());
    let one = matches!(field, ModeField::Errors).then(|| "1 error".to_owned());
    let item = ModeItem { field, text, one, tone: ModeTone::Quiet, bold: false };
    mode.field(&item, "q closes it")
}

fn quiet(text: &str) -> Vec<(String, ModeTone)> {
    vec![(text.into(), ModeTone::Quiet)]
}

#[test]
fn a_field_without_a_value_has_no_text() {
    let mode = ModeLine { name: "a.rs".into(), is_active: true, ..ModeLine::default() };
    for (own, text) in [
        (ModeField::Changed, "*"),
        (ModeField::ReadOnly, "read-only"),
        (ModeField::LineEnds, "CRLF"),
        (ModeField::Folder, ""),
        (ModeField::Place, ""),
        (ModeField::Part, ""),
        (ModeField::Branch, ""),
        (ModeField::Language, ""),
        (ModeField::Errors, "{} errors"),
        (ModeField::Warnings, "{} warnings"),
        (ModeField::Servers, ""),
        (ModeField::Counts, ""),
        (ModeField::Notes, ""),
    ] {
        assert_eq!(field(&mode, own, text), [], "{own}");
    }
    assert_eq!(field(&mode, ModeField::Name, ""), quiet("a.rs"));
}

#[test]
fn a_field_has_its_value_in_its_text() {
    let mark = |state| ServerMark::new("/bin/ra", state, None);
    let mode = ModeLine {
        name: "a.rs".into(),
        folder: "~/b".into(),
        state: FileState { is_changed: true, is_read_only: true, has_windows_line_ends: true },
        part: "Top".into(),
        place: Some((3, 7)),
        branch: Some("main".into()),
        language: "Rust".into(),
        errors: 1,
        warnings: 1,
        servers: vec![mark(Service::NotTrusted)],
        notes: vec!["2 outdated".into(), "[3]".into()],
        counts: vec![("Telegram".into(), 2), ("IRC".into(), 1)],
        ..ModeLine::default()
    };
    for (own, text, expected) in [
        (ModeField::Changed, "*", "*"),
        (ModeField::ReadOnly, "read-only", "read-only"),
        (ModeField::LineEnds, "CRLF", "CRLF"),
        (ModeField::Folder, "in {}", "in ~/b"),
        (ModeField::Place, "", "3:7"),
        (ModeField::Place, "Col {column}, Ln {line}", "Col 7, Ln 3"),
        (ModeField::Part, "", "Top"),
        (ModeField::Branch, "", "main"),
        (ModeField::Language, "", "Rust"),
        (ModeField::Errors, "{} errors", "1 error"),
        (ModeField::Warnings, "warnings {}", "warnings 1"),
    ] {
        assert_eq!(field(&mode, own, text), quiet(expected));
    }
    let off = vec![("ra not trusted".to_owned(), ModeTone::Warning)];
    assert_eq!(field(&mode, ModeField::Servers, ""), off);
    let counts = [quiet("Telegram 2"), quiet("IRC 1")].concat();
    assert_eq!(field(&mode, ModeField::Counts, ""), counts);
    let notes = [quiet("2 outdated"), quiet("[3]")].concat();
    assert_eq!(field(&mode, ModeField::Notes, ""), notes);
    // Only the pane with the keyboard focus shows the help for its keys.
    assert_eq!(field(&mode, ModeField::Keys, ""), []);
    let mode = ModeLine { is_active: true, errors: 11, ..mode };
    assert_eq!(field(&mode, ModeField::Keys, ""), quiet("q closes it"));
    assert_eq!(field(&mode, ModeField::Errors, "{} errors"), quiet("11 errors"));
}

#[test]
fn a_file_tells_its_folder_and_its_state() {
    let mut session = Session::new();
    session.open(FileId(1), "/home/work/src/a.rs", "one\ntwo");
    let mode = |session: &mut Session| session.editor.screen(9, 40).mode;
    let own = mode(&mut session);
    assert_eq!((own.name.as_str(), own.folder.as_str()), ("a.rs", "/home/work/src"));
    assert_eq!(own.state, FileState::default());
    session.press("x");
    let file = FileId(1);
    let kept = Event::Kept { file, has_windows_line_ends: true, is_read_only: true };
    session.editor.hear(kept);
    let fault = |is_error| Fault { start: 0, end: 1, is_error, message: "bad".into() };
    let faults = vec![fault(true), fault(false), fault(false)];
    session.editor.hear(Event::Faults { file, index: 0, edits: 1, faults });
    let own = mode(&mut session);
    let FileState { is_changed, is_read_only, has_windows_line_ends } = own.state;
    assert!(is_changed && is_read_only && has_windows_line_ends);
    assert_eq!((own.errors, own.warnings), (1, 2));
}

#[test]
fn a_listing_tells_that_it_has_new_names() {
    let mut session = listing();
    let is_changed = |session: &mut Session| session.editor.screen(20, 60).mode.state.is_changed;
    assert!(!is_changed(&mut session));
    session.editor.run(Command::DiredEditNames);
    assert!(!is_changed(&mut session));
    session.write("x");
    assert!(is_changed(&mut session));
}

#[test]
fn a_name_that_is_the_language_is_written_once() {
    let mode = |name: &str, language: &str| {
        let (name, language) = (name.into(), language.into());
        field(&ModeLine { name, language, ..ModeLine::default() }, ModeField::Language, "")
    };
    assert_eq!(mode("*terminal*", "Terminal"), []);
    assert_eq!(mode("src", "Dired"), quiet("Dired"));
}

#[test]
fn a_program_name_can_look_like_a_state() {
    let ready = Some(ServerState::Ready);
    let server = Service::Server(ServerId(1));
    let mode = |service, state| ModeLine {
        servers: vec![ServerMark::new("/bin/ra: b", service, state)],
        ..ModeLine::default()
    };
    let is_ready = mode(server, ready);
    assert_eq!(field(&is_ready, ModeField::Servers, ""), []);
    assert!(is_ready.to_string().ends_with("  [ra: b]"));
    let is_loading = mode(server, Some(ServerState::Loading));
    assert_eq!(field(&is_loading, ModeField::Servers, ""), quiet("ra: b loading"));
    assert!(is_loading.to_string().ends_with("  [ra: b: loading]"));
}
