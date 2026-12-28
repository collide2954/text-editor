#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, PluginVersion, TerminalId};
use text_editor_window::{Contents, Download, Effect, PluginJob, PluginNews, Row};

const OFFER: &str = "Download and install the Rust plugin from GitHub? C-c y for yes, C-c n for no";

fn rust(version: &str) -> PluginVersion {
    PluginVersion { id: "rust".into(), version: version.into(), sha256: [7; 32], file: None }
}

/// A session with these plugins and a Rust file.
fn with(plugins: Vec<PluginVersion>) -> Session {
    let mut session = Session::new();
    let effects = session.editor.set_plugins(plugins);
    session.take(effects);
    session.open(FileId(0), "/a.rs", "");
    session
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(9, 80).bottom
}

/// Presses keys, and draws the window before each one as the program does.
fn press(session: &mut Session, keys: &str) {
    for key in keys.split(' ') {
        bottom(session);
        session.press(key);
    }
}

/// What the thread with the plugins has to do since the last time.
fn jobs(session: &mut Session) -> Vec<PluginJob> {
    let effects = std::mem::take(&mut session.effects).into_iter();
    let jobs = effects.map(|effect| match effect {
        Effect::Plugins(job) => job,
        other => panic!("{other:?}"),
    });
    jobs.collect()
}

fn hear(session: &mut Session, news: PluginNews) {
    let effects = session.editor.hear_plugins(news);
    session.take(effects);
}

fn install() -> PluginJob {
    PluginJob::Download(Download::Install { id: "rust".into() })
}

#[test]
fn a_file_offers_its_plugin_and_nothing_happens_before_a_yes() {
    let mut session = with(Vec::new());
    assert_eq!(bottom(&mut session), OFFER);
    press(&mut session, "y n RET");
    assert_eq!((session.text().as_str(), jobs(&mut session)), ("yn\n", vec![]));
    assert_eq!(bottom(&mut session), OFFER);
    press(&mut session, "C-c y");
    assert_eq!(jobs(&mut session), [install()]);
    assert_eq!(session.editor.message(), "Downloading the Rust plugin");
    session.open(FileId(1), "/b.rs", "");
    press(&mut session, "C-c y");
    assert_eq!(session.editor.message(), "No question to answer");
    assert_eq!(jobs(&mut session), []);
}

#[test]
fn a_no_to_an_offer_holds() {
    let mut session = with(Vec::new());
    press(&mut session, "C-c n");
    let message = "The Rust plugin is not installed. Run install-plugin to install it";
    assert_eq!(session.editor.message(), message);
    press(&mut session, "x");
    session.open(FileId(1), "/b.rs", "");
    assert_eq!(bottom(&mut session), "");
    assert_eq!(jobs(&mut session), []);
}

#[test]
fn a_file_without_a_plugin_or_with_an_active_one_offers_nothing() {
    let mut session = with(vec![rust("1.0.0")]);
    session.open(FileId(1), "/b.txt", "");
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn questions_come_in_their_order() {
    let mut session = with(Vec::new());
    let (plugin, name, programs) = ("a".into(), "A".into(), vec!["b".into()]);
    session.editor.hear(Event::Asks { plugin, name, programs });
    assert_eq!(bottom(&mut session), OFFER);
    press(&mut session, "C-c n x");
    assert!(bottom(&mut session).starts_with("Allow the A plugin to run b?"));
}

fn asks(program: &str) -> Event {
    Event::Asks { plugin: "a".into(), name: "A".into(), programs: vec![program.into()] }
}

#[test]
fn a_question_that_was_never_shown_gets_no_answer() {
    let mut session = Session::with("");
    session.editor.hear(asks("one"));
    session.editor.hear(asks("two"));
    press(&mut session, "C-c y");
    hear(&mut session, PluginNews::Failed("something else".into()));
    session.calls.clear();
    press(&mut session, "C-c y");
    assert_eq!(session.calls, []);
    assert!(bottom(&mut session).starts_with("Allow the A plugin to run two?"));
    hear(&mut session, PluginNews::Failed("something else".into()));
    press(&mut session, "C-c y");
    let allow = Call::Allow { plugin: "a".into(), programs: vec!["two".into()] };
    assert_eq!(session.calls[0].call, allow);
}

#[test]
fn a_question_names_keys_that_work_in_the_terminal() {
    let mut session = with(Vec::new());
    press(&mut session, "C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    let screen = session.editor.screen(9, 80);
    let question: Vec<_> = screen.guide.iter().map(Row::text).collect();
    assert_eq!(question, ["Download and install the Rust plugin from GitHub?"]);
    assert_eq!(screen.bottom, "M-x answer-yes for yes, M-x answer-no for no");
    press(&mut session, "M-x");
    session.write("answer-yes");
    press(&mut session, "RET");
    assert_eq!(jobs(&mut session), [install()]);
}

#[test]
fn the_host_gets_the_packages_that_it_lacks() {
    let mut session = Session::new();
    let effects = session.editor.set_plugins(vec![rust("1.0.0")]);
    session.take(effects);
    assert_eq!(session.calls[0].call, Call::Plugins { active: vec![rust("1.0.0")] });
    session.answer(Ok(Answer::Lacking(vec![[7; 32]])));
    assert_eq!(jobs(&mut session), [PluginJob::Read(rust("1.0.0"))]);
    hear(&mut session, PluginNews::Package(vec![1]));
    assert_eq!(session.calls[1].call, Call::Package { bytes: vec![1] });
}

#[test]
fn a_package_that_this_window_no_longer_has_is_not_sent() {
    let mut session = with(vec![rust("1.0.0")]);
    let new = PluginVersion { sha256: [8; 32], ..rust("1.1.0") };
    let effects = session.editor.set_plugins(vec![new]);
    session.take(effects);
    session.answer(Ok(Answer::Lacking(vec![[7; 32]])));
    assert_eq!(jobs(&mut session), []);
}

#[test]
fn what_another_window_has_installed_reaches_the_host() {
    let mut session = with(vec![rust("1.0.0")]);
    let newer = |version| PluginNews::Newer {
        plugins: vec![rust(version)],
        releases: Vec::new(),
        message: "same".into(),
    };
    session.calls.clear();
    hear(&mut session, newer("1.0.0"));
    assert_eq!(session.calls, []);
    hear(&mut session, newer("1.1.0"));
    assert_eq!(session.calls[0].call, Call::Plugins { active: vec![rust("1.1.0")] });
    assert_eq!(bottom(&mut session), "same");
}

#[test]
fn a_new_plugin_reaches_the_host_at_once() {
    let mut session = with(Vec::new());
    press(&mut session, "M-x");
    session.write("install-pl");
    press(&mut session, "RET");
    let all = [
        ("adwaita", "theme"),
        ("adwaita-mode-line", "mode line"),
        ("bevel", "theme"),
        ("bittorrent", "torrent client"),
        ("endnote", "citations"),
        ("github", "code hosting"),
        ("go", ".go"),
        ("html", ".html .htm"),
        ("http", ".http .rest"),
        ("irc", "chat client"),
        ("javascript", ".js .mjs .cjs .jsx"),
        ("modus", "theme"),
        ("pixi", "package manager"),
        ("python", ".py .pyi"),
        ("rust", ".rs"),
        ("spotify", "music player"),
        ("studio", ".qmd"),
        ("telegram", "chat client"),
        ("toml-json-yaml", ".toml .json .geojson .webmanifest .jsonc .yaml .yml .cff"),
        ("typescript", ".ts .mts .cts .tsx"),
        ("vim", "key bindings"),
        ("which-key", "key hints"),
    ];
    assert_eq!(session.editor.offers(), all.map(|(id, files)| (id.into(), files.into())));
    session.write("Rust");
    assert_eq!(session.editor.offers(), [("rust".into(), ".rs".into())]);
    press(&mut session, "RET");
    assert_eq!(jobs(&mut session), [install()]);
    let message = "installed".to_owned();
    hear(
        &mut session,
        PluginNews::Active { plugins: vec![rust("1.0.0")], contents: Contents::default(), message },
    );
    assert_eq!(session.calls.last().unwrap().call, Call::Plugins { active: vec![rust("1.0.0")] });
    assert_eq!(bottom(&mut session), "installed");
    press(&mut session, "x");
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn a_failure_is_shown_and_the_next_file_asks_again() {
    let mut session = with(Vec::new());
    press(&mut session, "C-c y");
    hear(&mut session, PluginNews::Failed("there is no connection to GitHub".into()));
    assert_eq!(bottom(&mut session), "there is no connection to GitHub");
    press(&mut session, "x");
    assert_eq!(bottom(&mut session), "");
    session.open(FileId(1), "/b.rs", "");
    assert_eq!(bottom(&mut session), OFFER);
}

#[test]
fn a_plugin_goes_back_by_its_name() {
    let mut session = with(Vec::new());
    press(&mut session, "C-c n M-x");
    session.write("restore-plugin");
    press(&mut session, "RET");
    assert_eq!(session.editor.message(), "No plugin is installed");
    let mut session = with(vec![rust("1.1.0")]);
    press(&mut session, "M-x");
    session.write("restore-plugin");
    press(&mut session, "RET");
    assert_eq!(session.editor.offers(), [("rust".into(), "1.1.0".into())]);
    session.write("other");
    press(&mut session, "RET");
    assert_eq!(session.editor.message(), "No plugin matches other");
    press(&mut session, "M-x");
    session.write("restore-plugin");
    press(&mut session, "RET r RET");
    assert_eq!(jobs(&mut session), [PluginJob::Restore(rust("1.1.0"))]);
}
