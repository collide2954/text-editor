//! Tests of the list of the plugins.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_plugin::Manifest;
use text_editor_protocol::{Event, FileId, PluginVersion};
use text_editor_window::{Contents, Download, Effect, PluginJob, PluginNews};

const MANIFEST: &str = "id = 'chat'\nname = 'Chat'\nversion = '0.2.0'\ninterface = '1.7'\n\
    [code]\nwasm = 'chat.wasm'\nrights = ['network', 'sound']\nprograms = ['say']\n\
    [[command]]\nname = 'chat'\nhelp = 'Shows the rooms.'\n\
    [[command]]\nname = 'chat-reply'\nhelp = 'Replies.'\nviews = ['room']\nkeys = ['C-c C-r']\n";

fn version(id: &str, version: &str) -> PluginVersion {
    PluginVersion { id: id.into(), version: version.into(), ..PluginVersion::default() }
}

/// The version of a plugin from a file.
fn chat() -> PluginVersion {
    PluginVersion { file: Some("/work/chat.wasm".into()), ..version("chat", "0.2.0") }
}

fn hear(session: &mut Session, news: PluginNews) {
    let effects = session.editor.hear_plugins(news);
    session.take(effects);
}

/// What the thread with the plugins has to do since the last time.
fn jobs(session: &mut Session) -> Vec<PluginJob> {
    let effects = std::mem::take(&mut session.effects).into_iter();
    let jobs = effects.filter_map(|effect| match effect {
        Effect::Plugins(job) => Some(job),
        _ => None,
    });
    jobs.collect()
}

/// Runs a command by its name.
fn run(session: &mut Session, name: &str) {
    session.press("M-x");
    session.write(name);
    session.press("RET");
}

fn set_size(session: &mut Session, rows: usize, cells: usize) {
    let effects = session.editor.set_size(rows, cells);
    session.take(effects);
}

/// The list with an installed plugin and one from a file.
fn listed() -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/work/a.txt", "text");
    set_size(&mut session, 25, 90);
    let contents =
        || Contents { manifests: vec![Manifest::read(MANIFEST).unwrap()], ..Contents::default() };
    let plugins = vec![version("rust", "1.0.0"), chat()];
    let news = PluginNews::Active { plugins, contents: contents(), message: String::new() };
    hear(&mut session, news);
    run(&mut session, "list-plugins");
    assert_eq!(jobs(&mut session), [PluginJob::Contents]);
    session
}

/// The rows of a window that shows the whole list.
const ROWS: usize = 45;

fn rows(session: &mut Session) -> Vec<String> {
    let rows = session.editor.screen(ROWS, 90).rows.into_iter();
    let text = |row: text_editor_window::Row| {
        let mut line = String::new();
        for piece in row.pieces {
            let end = line.chars().count();
            line.extend(std::iter::repeat_n(' ', piece.cell.saturating_sub(end)));
            line.push_str(&piece.text);
        }
        line.trim_end().to_owned()
    };
    rows.map(text).collect()
}

/// The rows of the list from its first line, below the keys.
fn list(session: &mut Session) -> Vec<String> {
    let mut rows = rows(session);
    let head = rows.iter().position(|row| row.starts_with("  Plugin")).unwrap();
    rows.split_off(head)
}

/// The rows from the line of a plugin.
fn from(session: &mut Session, name: &str) -> Vec<String> {
    let mut rows = list(session);
    let line = rows.iter().position(|row| row.trim_start().starts_with(name)).unwrap();
    rows.split_off(line)
}

/// Moves the cursor to the line of a plugin.
fn go_to(session: &mut Session, name: &str) {
    session.press("M-<");
    let rows = rows(session);
    let line = rows.iter().position(|row| row.trim_start().starts_with(name)).unwrap();
    for _ in 0..line {
        session.press("n");
    }
}

#[test]
fn the_list_has_the_known_plugins_and_the_active_ones() {
    let mut session = listed();
    assert_eq!(
        rows(&mut session)[..4],
        [
            "  i    install                        l    load from a file",
            "  d    remove                         U    update all plugins",
            "  r    restore the previous version   g    show versions on GitHub",
            "  RET  show or hide details           q    close this list",
        ]
    );
    assert_eq!(
        list(&mut session),
        [
            "  Plugin                Kind              Installed",
            "  Adwaita               theme",
            "  Adwaita mode line     mode line",
            "  Bevel                 theme",
            "  BitTorrent            torrent client",
            "  Chat                                    0.2.0 from chat.wasm",
            "  EndNote               citations",
            "  GitHub                code hosting",
            "  Go                    language",
            "  HTML                  language",
            "  HTTP                  API client",
            "  IRC                   chat client",
            "  JavaScript            language",
            "  Modus                 theme",
            "  Pixi                  package manager",
            "  Python                language",
            "  Remote for Spotify    music player",
            "  Rust                  language          1.0.0",
            "  Studio                notebook",
            "  Telegram              chat client",
            "  TOML, JSON and YAML   language",
            "  TypeScript            language",
            "  Vim                   key bindings",
            "  which-key             key hints",
        ]
    );
    let screen = session.editor.screen(ROWS, 90);
    assert_eq!((screen.mode.name.as_str(), screen.mode.is_active), ("*plugins*", true));
    assert_eq!(screen.bottom, "", "the page has the keys");
    session.press("q");
    assert_eq!(session.editor.screen(ROWS, 90).mode.name, "a.txt");
    // The second list is the same buffer, so the file is the other one.
    run(&mut session, "list-plugins");
    session.press("C-x k");
    assert_eq!(session.editor.screen(ROWS, 90).mode.name, "a.txt");
}

#[test]
fn a_key_installs_updates_restores_and_removes_the_plugin_at_the_cursor() {
    let mut session = listed();
    go_to(&mut session, "Go");
    session.press("i");
    let install = PluginJob::Download(Download::Install { id: "go".into() });
    assert_eq!(jobs(&mut session), [install]);
    assert!(from(&mut session, "Go")[0].ends_with("downloading"));
    session.press("d");
    assert_eq!(session.editor.message(), "The Go plugin is not installed");
    go_to(&mut session, "Rust");
    session.press("r");
    assert_eq!(jobs(&mut session), [PluginJob::Restore(version("rust", "1.0.0"))]);
    session.press("d");
    assert_eq!(session.editor.prompt().unwrap().label, "Remove the Rust plugin? (y/n) ");
    session.press("n");
    assert_eq!(jobs(&mut session), []);
    session.press("d");
    session.press("y");
    assert_eq!(jobs(&mut session), [PluginJob::Remove(version("rust", "1.0.0"))]);
    session.press("U");
    assert_eq!(jobs(&mut session), [PluginJob::Download(Download::Look { all: false })]);
    session.press("g");
    assert_eq!(jobs(&mut session), [PluginJob::Download(Download::Look { all: true })]);
}

#[test]
fn the_details_name_the_rights_and_the_commands() {
    let mut session = listed();
    go_to(&mut session, "Chat");
    session.press("RET");
    let count = list(&mut session).len();
    assert_eq!(
        from(&mut session, "Chat")[1..6],
        [
            "    From      /work/chat.wasm",
            "    Programs  say",
            "    Uses      network, sound",
            "    Commands  chat                 Shows the rooms.",
            "              chat-reply  C-c C-r  Replies.",
        ]
    );
    // A line of the details belongs to the plugin above it.
    session.press("n");
    session.press("n");
    session.press("d");
    let label = "Remove the Chat plugin from /work/chat.wasm? (y/n) ";
    assert_eq!(session.editor.prompt().unwrap().label, label);
    session.press("n");
    session.press("RET");
    assert_eq!(list(&mut session).len(), count - 5);
    go_to(&mut session, "Python");
    session.press("RET");
    let shown = from(&mut session, "Python");
    assert_eq!(shown[1], "    Files     .py .pyi");
    assert!(shown[2].starts_with("  Remote for Spotify "));
    go_to(&mut session, "Telegram");
    session.press("RET");
    assert_eq!(session.editor.message(), "Telegram has no details before it is installed");
    assert!(from(&mut session, "Telegram")[1].starts_with("  TOML"));
    go_to(&mut session, "TOML");
    session.press("RET");
    let files =
        "    Files     .toml .json .geojson .webmanifest .jsonc .yaml .yml .cff Cargo.lock Pipfile";
    assert_eq!(from(&mut session, "TOML")[1], files);
}

#[test]
fn a_file_of_a_plugin_is_loaded_by_its_path() {
    let mut session = listed();
    go_to(&mut session, "Rust");
    run(&mut session, "load-plugin");
    // The prompt starts with the folder of the file that was shown before the list.
    assert_eq!(session.editor.prompt().unwrap().input, "/work/");
    session.write("own/new.wasm");
    session.press("RET");
    assert_eq!(jobs(&mut session), [PluginJob::Load("/work/own/new.wasm".into())]);
    // The same key loads a plugin again after a build.
    go_to(&mut session, "Chat");
    session.press("l");
    assert_eq!(session.editor.prompt().unwrap().input, "/work/chat.wasm");
    session.press("RET");
    assert_eq!(jobs(&mut session), [PluginJob::Load("/work/chat.wasm".into())]);
    assert_eq!(session.editor.message(), "Loading /work/chat.wasm");
}

#[test]
fn the_commands_of_the_list_work_only_in_it() {
    let mut session = listed();
    session.press("q");
    for name in ["plugins-install", "plugins-remove", "plugins-details", "plugins-check"] {
        run(&mut session, name);
        assert_eq!(session.editor.message(), "This command works only in *plugins*");
    }
    run(&mut session, "remove-plugin");
    session.write("rust");
    session.press("RET");
    assert_eq!(session.editor.prompt().unwrap().label, "Remove the Rust plugin? (y/n) ");
    assert_eq!(jobs(&mut session), []);
}

#[test]
fn a_narrow_window_wraps_the_details() {
    let mut session = listed();
    go_to(&mut session, "Chat");
    session.press("RET");
    set_size(&mut session, 24, 40);
    let rows = session.editor.screen(24, 40).rows;
    assert!(rows[7].pieces[1].text.starts_with("close"), "the keys are in one column");
    let pieces = rows.iter().skip(14).flat_map(|row| &row.pieces);
    let mut texts = pieces.map(|piece| (piece.cell + piece.text.chars().count(), &piece.text));
    assert!(texts.all(|(end, text)| end <= 40 && !text.contains('\u{2026}')));
    assert!(rows.len() > 20);
    let of_chat =
        rows.iter().find(|row| row.pieces[..].first().is_some_and(|own| own.text == "Chat"));
    assert_eq!(of_chat.unwrap().pieces[1].text, "0.2.0", "the details have the file");
}

/// The complete row of a plugin selects it, also after the end of its text.
#[test]
fn a_click_anywhere_in_a_row_selects_the_plugin() {
    let mut session = listed();
    let row = list(&mut session).len();
    let of_rust = |row: &String| row.starts_with("  Rust ");
    let row = rows(&mut session).iter().position(of_rust).unwrap_or(row);
    for cell in [0, 4, 89] {
        session.press("M->");
        let effects = session.editor.click(row, cell, false);
        session.take(effects);
        session.press("d");
        assert_eq!(session.editor.prompt().unwrap().label, "Remove the Rust plugin? (y/n) ");
        session.press("n");
    }
}

/// The lines stay in their places, also in a narrow window.
#[test]
fn the_versions_on_github_do_not_move_the_plugins() {
    for width in [40, 60, 90] {
        let mut session = listed();
        set_size(&mut session, 25, width);
        let rows = |session: &mut Session| {
            let rows = session.editor.screen(ROWS, width).rows.into_iter();
            rows.map(|row| row.pieces).collect::<Vec<_>>()
        };
        let before = rows(&mut session);
        let error = "GitHub did not respond within 30 seconds, so the version is not known";
        hear(&mut session, PluginNews::Newest(vec![("rust".into(), Err(error.into()))]));
        let after = rows(&mut session);
        assert_eq!(after.len(), before.len());
        for (old, new) in before.iter().zip(&after) {
            // In a narrow window, the new column replaces the installed versions.
            let same = if width == 40 { old.len().min(1) } else { old.len() };
            assert_eq!(new[..same], old[..same], "{width} cells");
        }
        // The details have the whole text if its column is too narrow.
        go_to(&mut session, "Rust");
        session.press("RET");
        let rows = session.editor.screen(ROWS, width).rows;
        let text: String =
            rows.iter().flat_map(|row| &row.pieces).map(|piece| piece.text.clone()).collect();
        assert!(text.contains("On GitHub"));
        assert!(text.replace(' ', "").contains("theversionisnotknown") || width == 90, "{text}");
    }
}

#[test]
fn a_long_name_leaves_out_the_kinds_in_a_narrow_window() {
    let mut session = listed();
    let manifest = "id = 'long'\nname = 'A plugin with a long name'\nversion = '1.0.0'\n\
        interface = '1'\ntheme = 'theme.toml'\n";
    let manifests = vec![Manifest::read(manifest).unwrap()];
    let contents = Contents { manifests, ..Contents::default() };
    let plugins = vec![version("long", "1.0.0")];
    hear(&mut session, PluginNews::Active { plugins, contents, message: String::new() });
    set_size(&mut session, 24, 45);
    let shown = list(&mut session);
    let rows = ["  Plugin                      Installed", "  A plugin with a long name   1.0.0"];
    assert_eq!(shown[..2], rows);
    assert!(!shown.concat().contains('\u{2026}'));
}

#[test]
fn a_question_names_the_file_of_a_plugin_that_is_not_from_a_release() {
    let mut session = listed();
    session.press("q");
    let asks = |plugin: &str, name: &str| Event::Asks {
        plugin: plugin.into(),
        name: name.into(),
        programs: vec!["a".into()],
    };
    for (event, question) in [
        (asks("rust", "Rust"), "Allow the Rust plugin to run a? C-c y for yes, C-c n for no"),
        (
            asks("chat", "Chat"),
            "Allow the Chat plugin from chat.wasm to run a? C-c y for yes, C-c n for no",
        ),
    ] {
        session.editor.hear(event);
        session.press("C-g");
        session.press("C-n");
        assert_eq!(session.editor.screen(ROWS, 90).bottom, question);
        session.press("C-c y");
    }
}
