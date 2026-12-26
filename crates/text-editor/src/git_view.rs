//! Pictures of the buffers of the Git view, with a small repository.

use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, Commit, Diff, Draft, FileId, Hunk, HunkLine,
    HunkLineKind, LastCommit, Log, Reply, Repository, Upstream,
};
use text_editor_window::{Editor, Effect};

use crate::page::tests::assert_picture;

const SIZE: (f32, f32) = (760.0, 460.0);
const ROWS: usize = 21;
const CELLS: usize = 86;

/// An editor with the number of its last call.
struct Session {
    editor: Editor,
    last: u64,
}

impl Session {
    fn new() -> Self {
        let mut session = Self { editor: Editor::default(), last: 0 };
        let effects = session.editor.set_size(ROWS, CELLS);
        session.take(effects);
        let effects = session.editor.open("/words/src/count.rs");
        session.take(effects);
        let (path, text) = ("/words/src/count.rs".into(), "mod count;\n".into());
        session.answer(Answer::Opened { file: FileId(0), path, text });
        session
    }

    fn take(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Send(request) = effect
                && matches!(
                    request.call,
                    Call::Open { .. }
                        | Call::Repository { .. }
                        | Call::Draft { .. }
                        | Call::Git { .. }
                )
            {
                self.last = request.id;
            }
        }
    }

    fn answer(&mut self, answer: Answer) {
        let effects = self.editor.receive(Reply { id: self.last, result: Ok(answer) });
        self.take(effects);
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.take(effects);
        }
    }

    fn assert_picture(&mut self, name: &str) {
        assert_picture(name, &self.editor.screen(ROWS, CELLS), SIZE, None);
    }
}

fn diff() -> Diff {
    let lines = [
        "     }",
        " ",
        "     pub fn total(&self) -> usize {",
        "-        self.words.len()",
        "+        self.words.values().sum()",
        "     }",
    ];
    let line = |text: &&str| {
        let kind = match text.as_bytes()[0] {
            b'-' => HunkLineKind::Old,
            b'+' => HunkLineKind::New,
            _ => HunkLineKind::Kept,
        };
        HunkLine { kind, text: (*text).into() }
    };
    let head = "@@ -16,6 +16,6 @@ impl Count".into();
    let hunks = vec![Hunk { head, start: 16, lines: lines.iter().map(line).collect() }];
    Diff { notes: Vec::new(), hunks, is_divisible: true }
}

fn repository() -> Repository {
    let file = |area, path: &str, state| ChangedFile {
        area,
        path: path.into(),
        state,
        id: 1,
        diff: (path == "src/count.rs").then(diff),
    };
    Repository {
        folder: "/words".into(),
        branch: Some("main".into()),
        last: Some(LastCommit { id: "4f1c2ab".into(), title: "Describe the counter".into() }),
        upstream: Some(Upstream { name: "origin/main".into(), distance: Some((1, 0)) }),
        unpushed: commits()[..1].to_vec(),
        files: vec![
            file(Area::Untracked, "notes.txt", ChangeState::New),
            file(Area::Unstaged, "src/count.rs", ChangeState::Modified),
            file(Area::Unstaged, "src/old.rs", ChangeState::Deleted),
            file(Area::Staged, "README.md", ChangeState::Modified),
            file(Area::Staged, "main.rs", ChangeState::Renamed { from: "print.rs".into() }),
        ],
        ..Repository::default()
    }
}

/// The commits are so old that their dates have the year and not the time.
fn commits() -> Vec<Commit> {
    let commit = |(id, title, author, names): &(&str, &str, &str, &[&str])| Commit {
        id: id.repeat(6),
        short: (*id).into(),
        title: (*title).into(),
        author: (*author).into(),
        time: 1_704_196_800,
        names: names.iter().map(|name| (*name).into()).collect(),
    };
    let list: [(&str, &str, &str, &[&str]); 4] = [
        ("4f1c2ab", "Describe the counter", "Zoë Ångström", &["main"]),
        ("91d0e77", "Merge topic", "Zoë Ångström", &["origin/main", "v1.0.0"]),
        (
            "c30b5d2",
            "Count each word as often as it occurs, and not once",
            "A Long Name of a Person",
            &[],
        ),
        ("07aa419", "Count the words", "Kim", &[]),
    ];
    list.iter().map(commit).collect()
}

#[test]
fn the_git_view_looks_as_it_did() {
    let mut session = Session::new();
    session.press("C-x g");
    session.answer(Answer::Repository(Box::new(repository())));
    session.press("n n TAB");
    session.answer(Answer::Repository(Box::new(repository())));
    session.press("n down down down down C-SPC down C-e");
    session.assert_picture("git");

    session.press("C-g l l");
    let (commits, branch) = (commits(), Some("main".into()));
    let log = Log { folder: "/words".into(), branch, commits, has_more: true };
    session.answer(Answer::Log(Box::new(log)));
    session.press("n");
    session.assert_picture("git-log");
    session.press("q");

    session.press("c c");
    let file = repository().files.swap_remove(1);
    let files = vec![ChangedFile { area: Area::Staged, ..file }];
    session.answer(Answer::Draft(Draft { message: String::new(), id: 1, pushed_to: None, files }));
    let title = "Count each word as often as it occurs, and return zero for a missing word";
    session.editor.paste(title);
    session.press("RET RET");
    session.editor.paste("The total was the number of different words.");
    session.assert_picture("commit");
}
