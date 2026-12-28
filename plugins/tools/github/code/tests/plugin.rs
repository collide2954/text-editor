//! The plugin with a window and a made-up GitHub.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use serde_json::{Value, json};
use shared::{DRAFT, LIST, NOW, RUN, Reply, TEXT, Window, World, ok, refused, text, with};
use text_editor_interface::{Answer, Form, ToPlugin, Tone, ViewId, skeleton};

const PULLS: &str = "GET /repos/ada/tool/pulls?state=open&sort=updated&direction=desc&per_page=50";
const ISSUES: &str =
    "GET /repos/ada/tool/issues?state=open&sort=updated&direction=desc&per_page=100";
const RUNS: &str = "GET /repos/ada/tool/actions/runs?per_page=30";
const THREAD: ViewId = ViewId(10);

fn user(name: &str) -> Value {
    json!({ "login": name })
}

fn issue(number: u64, title: &str) -> Value {
    json!({
        "number": number, "title": title, "user": user("ben"), "state": "open",
        "labels": [{ "name": "bug" }], "body": "It is **broken**.", "state_reason": null,
        "created_at": "2026-12-25T10:00:00Z", "updated_at": "2026-12-26T11:58:00Z",
    })
}

fn pull(number: u64, title: &str) -> Value {
    json!({
        "number": number, "title": title, "user": user("eve"), "state": "open", "draft": true,
        "labels": [], "merged_at": null, "updated_at": "2026-12-26T09:00:00Z",
        "head": { "label": "eve:font", "ref": "font", "sha": "abcdef1234" },
        "base": { "label": "ada:main", "ref": "main", "sha": "0" },
        "additions": 12, "deletions": 3, "changed_files": 1, "mergeable": false,
    })
}

fn run(id: u64, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "name": "Check", "display_title": "Fix the font", "head_branch": "fix/font",
        "head_sha": "abcdef1234", "event": "push", "status": status, "conclusion": conclusion,
        "actor": user("ada"), "created_at": "2026-12-26T11:55:00Z",
        "run_started_at": "2026-12-26T11:55:00Z", "updated_at": "2026-12-26T11:58:10Z",
    })
}

fn runs(all: &[Value]) -> Reply {
    ok(&json!({ "workflow_runs": all }))
}

fn job(id: u64, name: &str, status: &str, conclusion: Option<&str>) -> Value {
    let end = conclusion.map(|_| "2026-12-26T11:57:00Z");
    json!({
        "id": id, "name": name, "status": status, "conclusion": conclusion,
        "started_at": "2026-12-26T11:55:00Z", "completed_at": end,
        "steps": [
            { "name": "Set up", "status": "completed", "conclusion": "success" },
            { "name": "Test", "status": status, "conclusion": conclusion },
        ],
    })
}

fn comment(id: u64, name: &str, time: &str, body: &str) -> Value {
    json!({ "id": id, "user": user(name), "body": body, "created_at": time })
}

fn trimmed(line: &str) -> String {
    line.replace(" | ", " ")
}

/// Opens issue 7 without comments.
async fn open_issue(world: &World, window: &mut Window) {
    world.on("GET /repos/ada/tool/issues/7", ok(&issue(7, "The font is wrong")));
    world.on("GET /repos/ada/tool/issues/7/comments?per_page=100", ok(&json!([])));
    world.on(ISSUES, ok(&json!([issue(7, "The font is wrong")])));
    window.start("github-issues", "/p/src/main.rs");
    window.settle().await;
    window.at("github-open", "#7");
    window.settle().await;
    assert_eq!(window.shown, Some(THREAD));
    world.lines();
}

#[tokio::test(start_paused = true)]
async fn the_pull_requests_of_a_project_are_listed() {
    let world = World::new();
    let mut merged = pull(12, "Old\nwork");
    merged["merged_at"] = json!("2026-12-26T09:00:00Z");
    merged["user"] = Value::Null;
    world.on(PULLS, ok(&json!([pull(13, "Fix the \u{202e}font"), merged])));
    with(&world, async |window| {
        window.start("github-pull-requests", "/p/src/deep/main.rs");
        window.settle().await;
        assert_eq!(window.status(), "ada/tool, open pull requests");
        assert_eq!(
            window.content(),
            ["#13 | draft | Fix the font | eve | 09:00", "#12 | merged | Old work | ghost | 09:00",]
        );
        assert_eq!(window.lines()[window.cursor as usize], window.content()[0]);
        assert_eq!((window.tone("Fix"), window.tone("Old")), (Tone::Plain, Tone::Quiet));
        window.at("github-browse", "#13");
        assert_eq!(window.browsed().await, "https://github.com/ada/tool/issues/13");
        window.at("github-browse", "pull requests");
        assert_eq!(window.said().await, "The cursor is not at an entry");
    })
    .await;
    let requests = world.requests.take();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].token, None);
}

/// The list of issues from GitHub also has the pull requests.
#[tokio::test(start_paused = true)]
async fn issues_are_read_until_there_are_enough_of_them() {
    let world = World::new().signed_in();
    let next = "https://api.github.com/repos/ada/tool/issues?page=2";
    let link = format!("<https://api.github.com/x>; rel=\"prev\", <{next}>; rel=\"next\"");
    let mut other = issue(5, "A pull request");
    other["pull_request"] = json!({ "merged_at": null });
    let first: Vec<_> = (100..115).map(|number| issue(number, "One")).chain([other]).collect();
    let second: Vec<_> = (120..140).map(|number| issue(number, "Two")).collect();
    let far = "<https://example.com/repos?page=3>; rel=\"next\"";
    let third = "<https://api.github.com/repos/ada/tool/issues?page=3>; rel=\"next\"";
    world.on(ISSUES, ok(&json!(first)).header("Link", &link));
    world.on("GET /repos/ada/tool/issues?page=2", ok(&json!(second)).header("link", third));
    let last = ok(&json!([issue(139, "Two"), issue(150, "Three")]));
    world.on("GET /repos/ada/tool/issues?page=3", last.header("Link", far));
    with(&world, async |window| {
        window.start("github-issues", "/p");
        window.settle().await;
        assert_eq!(window.content().len(), 36);
        assert_eq!(window.content()[35], "m adds the next entries");
        window.at("github-more", "#100");
        window.settle().await;
        // An entry that has moved to the next part is there only once, and no request goes to
        // another server.
        assert_eq!(window.content().len(), 36);
        assert_eq!(trimmed(&window.content()[35]), "#150 Three bug ben 11:58");
        window.at("github-more", "#100");
        assert_eq!(window.said().await, "The list is complete");
    })
    .await;
    assert_eq!(world.requests.borrow()[0].token.as_deref(), Some("Bearer secret"));
}

#[tokio::test(start_paused = true)]
async fn a_list_changes_its_kind_its_state_and_its_search() {
    let world = World::new();
    let closed = PULLS.replace("open", "closed");
    let all = PULLS.replace("open", "all");
    for line in [PULLS, &closed, &all, ISSUES] {
        world.on(line, ok(&json!([])));
    }
    let search =
        "GET /search/issues?q=repo%3Aada%2Ftool+is%3Apr+is%3Aopen+%22two+words%22+%26&per_page=50";
    world.on(search, ok(&json!({ "items": [issue(3, "Found")] })));
    world.on(RUNS, runs(&[run(1, "completed", Some("success"))]));
    world.on(&format!("{RUNS}&status=failure"), runs(&[]));
    with(&world, async |window| {
        window.start("github-pull-requests", "/p");
        window.settle().await;
        assert_eq!(window.content(), ["There are no open pull requests"]);
        window.at("github-search", "");
        let (label, form) = window.typed(" \"two words\" & ").await;
        assert_eq!(
            (label.as_str(), form),
            ("Search in pull requests: ", Form::Text { initial: String::new() })
        );
        window.settle().await;
        assert_eq!(trimmed(&window.content()[0]), "#3 Found bug ben 11:58");
        assert_eq!(window.status(), r#"ada/tool, open pull requests with "\"two words\" &""#);
        window.at("github-show-pull-requests", "");
        window.settle().await;
        for expected in ["closed pull requests", "pull requests", "open pull requests"] {
            window.at("github-state", "");
            window.settle().await;
            assert_eq!(window.content(), [format!("There are no {expected}")]);
        }
        window.at("github-show-issues", "");
        window.settle().await;
        assert_eq!(window.status(), "ada/tool, open issues");
        window.at("github-show-runs", "");
        window.settle().await;
        assert_eq!(window.content(), ["passed | Fix the font | Check | fix/font | 11:55 | 3m 10s"]);
        window.at("github-search", "");
        assert_eq!(window.said().await, "GitHub can only search in issues and pull requests");
        window.at("github-state", "");
        window.settle().await;
        assert_eq!(window.content(), ["There are no failed CI runs"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pull_request_shows_its_state_and_all_comments_by_time() {
    let world = World::new();
    let mut own = issue(13, "Fix the font");
    own["pull_request"] = json!({ "merged_at": null });
    own["draft"] = json!(true);
    own["body"] = json!("<!-- template -->\r\nCloses #7\r\n");
    let base = "GET /repos/ada/tool";
    world.on(&format!("{base}/issues/13"), ok(&own));
    let comments = json!([
        comment(1, "ben", "2026-12-26T09:00:00Z", "First"),
        comment(2, "ben", "2026-12-26T11:00:00Z", "```\nlast  one\n```"),
    ]);
    world.on(&format!("{base}/issues/13/comments?per_page=100"), ok(&comments));
    world.on(&format!("{base}/pulls/13"), ok(&pull(13, "Fix the font")));
    let review = |id: u64, state: &str, body: &str| {
        json!({ "id": id, "user": user("ada"), "body": body, "state": state,
                "submitted_at": "2026-12-26T10:00:00Z" })
    };
    let mut pending = review(3, "PENDING", "");
    pending.as_object_mut().unwrap().remove("submitted_at");
    let reviews =
        json!([review(1, "COMMENTED", ""), review(2, "CHANGES_REQUESTED", "No"), pending]);
    world.on(&format!("{base}/pulls/13/reviews?per_page=100"), ok(&reviews));
    let mut remark = comment(1, "ada", "2026-12-26T10:30:00Z", "Here");
    remark["path"] = json!("src/a.rs");
    remark["line"] = Value::Null;
    remark["original_line"] = json!(8);
    world.on(&format!("{base}/pulls/13/comments?per_page=100"), ok(&json!([remark])));
    let checks = format!("{base}/actions/runs?head_sha=abcdef1234&per_page=50");
    let mut other = run(2, "completed", Some("success"));
    other["name"] = json!("Docs");
    let mut second = run(4, "completed", Some("failure"));
    second["event"] = json!("pull_request");
    let old = run(3, "completed", Some("success"));
    let all = [run(1, "completed", Some("failure")), second, other.clone(), old];
    world.on(&checks, runs(&all));
    let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-\told\n+\tnew\n";
    world.on(&format!("{base}/pulls/13"), text(diff));
    world.on(&format!("{base}/actions/runs/2"), ok(&other));
    let jobs = json!({ "jobs": [job(5, "linux", "completed", Some("success"))] });
    world.on(&format!("{base}/actions/runs/2/jobs?per_page=100"), ok(&jobs));
    world.on(PULLS, ok(&json!([])));
    with(&world, async |window| {
        window.start("github-pull-requests", "/p");
        window.settle().await;
        window.at("github-number", "");
        window.typed("#13").await;
        window.settle().await;
        assert_eq!(window.status(), "draft pull request");
        assert_eq!(window.views[&THREAD].name, "*ada/tool#13*");
        assert_eq!(
            window.content(),
            [
                "Fix the font",
                "draft pull request #13 by ben, 25 Dec",
                "eve:font into main, +12 -3 in 1 file",
                "There are conflicts with main",
                "labels: bug",
                "CI failed: Check",
                "CI passed: Docs",
                "",
                "Closes #7",
                "",
                "ben | 09:00",
                "First",
                "",
                "ada | 10:00 requested changes",
                "No",
                "",
                "ada | 10:30 on src/a.rs, line 8",
                "Here",
                "",
                "ben | 11:00",
                "```",
                "last  one",
                "```",
                "",
            ]
        );
        assert_eq!(window.tone("conflicts"), Tone::Wrong);

        window.at("github-diff", "");
        window.settle().await;
        assert_eq!(window.shown, Some(TEXT));
        assert_eq!(window.status(), "changes of ada/tool#13, 1 file");
        assert_eq!(window.content()[4..], ["-    old", "+    new"]);
        window.at("github-next", "+    new");
        assert_eq!(window.said().await, "This is the last one");
        window.at("github-previous", "+    new");
        window.settle().await;
        assert_eq!(window.lines()[window.cursor as usize], "diff --git a/x b/x");

        window.shown = Some(THREAD);
        window.at("github-checks", "");
        let (label, form) = window.typed("Docs").await;
        assert_eq!(label, "CI run: ");
        assert!(matches!(form, Form::Choice { choices } if choices.len() == 4));
        window.settle().await;
        assert_eq!(window.status(), "ada/tool, Docs passed");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_comment_is_sent_once_and_leaves_the_input_only_after_that() {
    let world = World::new().signed_in();
    let send = "POST /repos/ada/tool/issues/7/comments";
    world.on(send, refused(422, "Validation Failed"));
    world.on(send, ok(&comment(9, "ada", "2026-12-26T12:00:00Z", "Thanks\nall")));
    with(&world, async |window| {
        open_issue(&world, window).await;
        window.at("github-comment", "");
        assert_eq!(window.said().await, "The comment is empty");
        window.inputs.insert(THREAD, "Thanks\nall".into());
        window.at("github-comment", "");
        assert_eq!(window.said().await, "GitHub refused this (422): Validation Failed");
        window.settle().await;
        assert_eq!(window.inputs[&THREAD], "Thanks\nall");
        window.at("github-comment", "");
        window.at("github-comment", "");
        assert_eq!(window.said().await, "The last comment is still on its way");
        assert_eq!(window.said().await, "The comment is on GitHub");
        window.settle().await;
        assert_eq!(window.inputs[&THREAD], "");
        assert_eq!(window.unfinished, None);
        assert!(window.lines().contains(&"Thanks".into()));
    })
    .await;
    let requests = world.requests.take();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].body, r#"{"body":"Thanks\nall"}"#);
}

/// A new command replaces only what reads.
#[tokio::test(start_paused = true)]
async fn another_command_does_not_stop_a_comment() {
    let world = World::new().signed_in();
    world.on(
        "POST /repos/ada/tool/issues/7/comments",
        ok(&comment(9, "ada", "2026-12-26T12:00:00Z", "A")),
    );
    with(&world, async |window| {
        open_issue(&world, window).await;
        window.inputs.insert(THREAD, "A".into());
        world.is_silent.set(true);
        window.at("github-comment", "");
        window.settle().await;
        assert!(window.views[&THREAD].is_unfinished);
        assert!(window.unfinished.is_some());
        window.at("github-reload", "");
        assert_eq!(window.said().await, "Waiting for GitHub");
        window.at("github-reload", "");
        assert_eq!(window.said().await, "Waiting for GitHub");
        // The time of all requests ends after a minute.
        let last = window.said().await;
        assert_eq!(
            last,
            "The server did not respond. Look on GitHub whether the change has arrived"
        );
        assert_eq!(window.said().await, "The server did not respond");
        window.settle().await;
        assert_eq!((window.inputs[&THREAD].as_str(), &window.unfinished), ("A", &None));
        assert!(!window.views[&THREAD].is_unfinished);
    })
    .await;
    assert_eq!(world.lines().iter().filter(|line| line.starts_with("POST")).count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_message_about_a_long_request_goes_away() {
    let world = World::new();
    for title in ["Old", "New"] {
        world.on(PULLS, ok(&json!([pull(13, title)])));
    }
    with(&world, async |window| {
        window.start("github-pull-requests", "/p");
        window.settle().await;
        world.is_silent.set(true);
        window.at("github-refresh", "#13");
        assert_eq!(window.said().await, "Waiting for GitHub");
        assert_eq!(window.tone("Old"), Tone::Plain, "the old entries stay");
        window.respond(&world);
        assert_eq!(window.said().await, "");
        window.settle().await;
        assert_eq!(window.tone("New"), Tone::Plain);
    })
    .await;
}

/// Returns the number of lines with bars in the visible view.
fn bars(window: &Window) -> usize {
    let lines = &window.views[&window.shown.unwrap()].lines;
    lines.iter().filter(|line| skeleton::is_pending(line)).count()
}

#[tokio::test(start_paused = true)]
async fn each_view_opens_with_bars_before_the_answer() {
    let world = World::new().signed_in();
    let failed = run(1, "completed", Some("failure"));
    world.on(RUNS, runs(std::slice::from_ref(&failed)));
    world.on("GET /repos/ada/tool/actions/runs/1", ok(&failed));
    let jobs = [
        job(4, "Lint", "completed", Some("success")),
        job(5, "Test", "completed", Some("failure")),
    ];
    world.on("GET /repos/ada/tool/actions/runs/1/jobs?per_page=100", ok(&json!({ "jobs": jobs })));
    world.on("GET /repos/ada/tool/actions/jobs/5/logs", text("One\n##[error]Two"));
    with(&world, async |window| {
        let wait = async |window: &mut Window, view, count| {
            window.settle().await;
            assert_eq!((window.shown, bars(window)), (Some(view), count));
            let cursor = window.cursor as usize;
            let first = window.lines().len() - window.content().len();
            window.respond(&world);
            window.settle().await;
            world.is_silent.set(true);
            assert_eq!(bars(window), 0);
            (cursor, first)
        };
        world.is_silent.set(true);
        window.start("github-runs", "/p");
        let (cursor, first) = wait(window, LIST, 12).await;
        assert_eq!(
            (cursor, window.cursor as usize),
            (first, first),
            "the cursor is at the first entry"
        );
        window.at("github-open", "Fix the font");
        window.settle().await;
        assert!(window.content()[0].contains("Fix the font"), "the list knows the run");
        wait(window, RUN, 6).await;
        assert!(window.lines()[window.cursor as usize].contains("Test"));
        window.at("github-log", "Test");
        wait(window, TEXT, 12).await;
        assert!(window.lines()[window.cursor as usize].contains("Two"));
    })
    .await;
}

/// A view without an answer returns to its earlier content, or closes if it had none.
#[tokio::test(start_paused = true)]
async fn bars_do_not_stay_without_an_answer() {
    let world = World::new();
    world.on(PULLS, ok(&json!([pull(13, "Fix the font")])));
    world.on(ISSUES, refused(503, "Later"));
    world.on(RUNS, ok(&json!({ "workflow_runs": [] })));
    with(&world, async |window| {
        window.start("github-pull-requests", "/p");
        window.settle().await;
        window.at("github-show-issues", "");
        assert!(window.said().await.starts_with("GitHub refused this"));
        window.settle().await;
        assert_eq!(window.status(), "ada/tool, open pull requests");
        assert!(window.content()[0].contains("Fix the font"));
        // A command that ends at once does not stop the request, and one with a question does.
        world.is_silent.set(true);
        window.at("github-show-issues", "");
        window.settle().await;
        window.at("github-more", "");
        assert_eq!(window.said().await, "The content is still loading");
        assert_eq!((window.status(), bars(window)), ("ada/tool, open issues", 12));
        window.at("github-number", "");
        window.answer(None).await;
        window.settle().await;
        assert_eq!((window.status(), bars(window)), ("ada/tool, open pull requests", 0));
        // The user can close the view before the answer.
        window.at("github-show-runs", "");
        window.settle().await;
        window.views.remove(&LIST);
        window.shown = None;
        window.tell(ToPlugin::Closed { view: LIST });
        window.respond(&world);
        window.settle().await;
        assert_eq!((window.shown, window.views.len()), (None, 0));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_issue_closes_and_opens_after_a_question() {
    let world = World::new().signed_in();
    let mut closed = issue(7, "The font is wrong");
    closed["state"] = json!("closed");
    world.on("PATCH /repos/ada/tool/issues/7", ok(&closed));
    world.on("PATCH /repos/ada/tool/issues/7", ok(&issue(7, "The font is wrong")));
    with(&world, async |window| {
        open_issue(&world, window).await;
        for answer in [None, Some(Answer::Confirmed(false))] {
            window.at("github-close", "");
            window.answer(answer).await;
            window.settle().await;
        }
        assert_eq!(world.lines(), [""; 0]);
        window.at("github-close", "");
        let question = window.answer(Some(Answer::Confirmed(true))).await;
        assert_eq!(question, ("Close ada/tool#7?".into(), Form::Confirmation));
        assert_eq!(window.said().await, "ada/tool#7 is closed");
        window.settle().await;
        assert_eq!(window.status(), "closed issue");
        window.at("github-close", "");
        let (question, _) = window.answer(Some(Answer::Confirmed(true))).await;
        assert_eq!(question, "Open ada/tool#7 again?");
        assert_eq!(window.said().await, "ada/tool#7 is open");
        window.at("github-diff", "");
        assert_eq!(window.said().await, "This is an issue, not a pull request");
    })
    .await;
    let bodies: Vec<_> = world.requests.take().into_iter().map(|request| request.body).collect();
    assert_eq!(bodies, [r#"{"state":"closed"}"#, r#"{"state":"open"}"#]);
}

#[tokio::test(start_paused = true)]
async fn a_new_issue_keeps_its_text_until_it_exists() {
    let world = World::new().signed_in();
    world.on(ISSUES, ok(&json!([])));
    world.on("POST /repos/ada/tool/issues", refused(403, "Resource not accessible"));
    world.on("POST /repos/ada/tool/issues", ok(&issue(8, "It fails")));
    with(&world, async |window| {
        window.start("github-issues", "/p");
        window.settle().await;
        window.at("github-new-issue", "");
        window.typed("  ").await;
        assert_eq!(window.said().await, "An issue needs a title");
        window.at("github-new-issue", "");
        window.typed("It fails").await;
        window.settle().await;
        assert_eq!(window.shown, Some(DRAFT));
        window.inputs.insert(DRAFT, "Always".into());
        window.at("github-create", "");
        assert_eq!(window.said().await, "GitHub refused this (403): Resource not accessible");
        window.settle().await;
        assert_eq!(window.inputs[&DRAFT], "Always");
        // A second new issue would lose the text of the first one.
        window.shown = Some(LIST);
        window.at("github-new-issue", "");
        assert_eq!(window.said().await, "This issue is not created yet. C-c C-k discards it");
        assert_eq!(window.shown, Some(DRAFT));
        window.attach(100);
        window.settle().await;
        assert!(window.views.contains_key(&DRAFT));
        window.shown = Some(DRAFT);
        window.at("github-create", "");
        assert_eq!(window.said().await, "ada/tool#8 is created");
        window.settle().await;
        assert_eq!(window.shown, Some(THREAD));
        assert!(!window.views.contains_key(&DRAFT));
        window.shown = Some(LIST);
        window.at("github-new-issue", "");
        window.typed("Other").await;
        window.settle().await;
        window.at("github-discard", "");
        window.settle().await;
        assert!(!window.views.contains_key(&DRAFT));
    })
    .await;
    let body = &world.requests.borrow()[1].body;
    assert_eq!(body, r#"{"body":"Always","title":"It fails"}"#);
}

#[tokio::test(start_paused = true)]
async fn a_failed_run_leads_to_the_first_error_of_its_log() {
    let world = World::new().signed_in();
    world.on(RUNS, runs(&[run(1, "completed", Some("failure"))]));
    world.on("GET /repos/ada/tool/actions/runs/1", ok(&run(1, "completed", Some("failure"))));
    let jobs = json!({ "jobs": [
        job(5, "lint", "completed", Some("success")),
        job(6, "linux", "completed", Some("failure")),
        job(7, "docs", "completed", Some("skipped")),
    ] });
    world.on("GET /repos/ada/tool/actions/runs/1/jobs?per_page=100", ok(&jobs));
    let place = "https://logs.example.com/6?sig=a%2Bb";
    let log = "\u{feff}2026-12-26T11:55:01.1234567Z ##[group]Run cargo test\n\
        2026-12-26T11:55:01.1234567Z \u{1b}[36;1mcargo test\u{1b}[0m\n\
        2026-12-26T11:55:01.1234567Z ##[endgroup]\n\
        2026-12-26T11:55:02.1234567Z running\t1 test\n\
        2026-12-26T11:55:02.1234567Z \u{1b}[31merror[E0308]\u{1b}[0m: mismatched types\n\
        2026-12-26T11:55:02.1234567Z \n\
        2026-12-26T11:55:03.1234567Z ##[error]Process completed with exit code 101.\n";
    let redirect = Reply { code: 302, headers: Vec::new(), body: String::new() };
    world.on("GET /repos/ada/tool/actions/jobs/6/logs", redirect.header("location", place));
    world.on("GET logs.example.com/6?sig=a%2Bb", text(log));
    let rerun = "POST /repos/ada/tool/actions/runs/1/rerun-failed-jobs";
    world.on(rerun, Reply { code: 201, ..ok(&json!({})) });
    with(&world, async |window| {
        window.start("github-runs", "/p");
        window.settle().await;
        window.at("github-open", "Fix the font");
        window.settle().await;
        assert_eq!(window.status(), "ada/tool, Check failed");
        assert_eq!(
            window.content(),
            [
                "Fix the font",
                "push on fix/font (abcdef1) by ada, 11:55",
                "Check failed, 3m 10s",
                "",
                "passed | lint | 2m 00s",
                "failed | linux | 2m 00s",
                "failed | Test",
                "skipped | docs | 2m 00s",
            ]
        );
        assert_eq!(window.lines()[window.cursor as usize], "failed | linux | 2m 00s");
        window.at("github-log", "docs");
        assert_eq!(window.said().await, "The job was skipped, so it lacks a log");
        window.at("github-browse", "linux");
        assert_eq!(window.browsed().await, "https://github.com/ada/tool/actions/runs/1/job/6");
        world.lines();
        // The line of a step belongs to its job.
        window.at("github-log", "Test");
        window.settle().await;
        assert_eq!(window.status(), "log of linux, 1 error");
        assert_eq!(
            window.content(),
            [
                "Run cargo test",
                "cargo test",
                "running    1 test",
                "error[E0308]: mismatched types",
                "",
                "Process completed with exit code 101.",
            ]
        );
        assert_eq!(window.lines()[window.cursor as usize], "error[E0308]: mismatched types");
        // The server with the logs does not get the token.
        let tokens: Vec<_> = world.requests.take().into_iter().map(|own| own.token).collect();
        assert_eq!(tokens, [Some("Bearer secret".into()), None]);

        window.shown = Some(RUN);
        window.at("github-cancel", "");
        assert_eq!(window.said().await, "The run has already ended");
        window.at("github-rerun", "");
        let (question, _) = window.answer(Some(Answer::Confirmed(true))).await;
        assert_eq!(question, "Run the failed jobs of Check on fix/font again?");
        assert_eq!(window.said().await, "The failed jobs run again");
        window.settle().await;
        assert_eq!(world.lines()[0], rerun);
    })
    .await;
}

/// GitHub returns such runs for the first pull request of a person, and after a wrong workflow file.
#[tokio::test(start_paused = true)]
async fn a_run_without_jobs_has_a_reason() {
    let world = World::new();
    let blocked = run(1, "completed", Some("action_required"));
    let failed = run(2, "completed", Some("startup_failure"));
    world.on(RUNS, runs(&[blocked.clone(), failed.clone()]));
    for (id, own) in [(1, blocked), (2, failed)] {
        world.on(&format!("GET /repos/ada/tool/actions/runs/{id}"), ok(&own));
        let jobs = format!("GET /repos/ada/tool/actions/runs/{id}/jobs?per_page=100");
        world.on(&jobs, ok(&json!({ "jobs": [] })));
    }
    with(&world, async |window| {
        window.start("github-runs", "/p");
        window.settle().await;
        window.at("github-open", "blocked");
        window.settle().await;
        assert_eq!(window.content()[2..], ["Check waits for the approval of a maintainer", ""]);
        window.at("github-rerun", "");
        assert_eq!(window.said().await, "A maintainer must approve the run on GitHub first");
        window.shown = Some(LIST);
        window.at("github-watch-run", "blocked");
        let said = "Check on fix/font needs the approval of a maintainer";
        assert_eq!(window.said().await, said);
        window.at("github-open", "failed");
        window.settle().await;
        let reason = "GitHub ended the run before its first job";
        assert_eq!(window.content()[2..], ["Check failed, 3m 10s", reason, ""]);
        window.at("github-log", "");
        assert_eq!(window.said().await, "The cursor is not at a job");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_run_is_reported() {
    let world = World::new().signed_in();
    let branch = "GET /repos/ada/tool/actions/runs?branch=fix%2Ffont&per_page=50";
    let mut old = run(1, "in_progress", None);
    old["head_sha"] = json!("0000000000");
    world.on(branch, runs(&[run(2, "queued", None), run(3, "completed", Some("success")), old]));
    let own = "GET /repos/ada/tool/actions/runs/2";
    world.on(own, ok(&run(2, "in_progress", None)));
    world.on(own, refused(500, "Server error"));
    world.on(own, ok(&run(2, "completed", Some("failure"))));
    with(&world, async |window| {
        window.start("github-watch", "/p/a.rs");
        assert_eq!(window.said().await, "A message will tell the end of Check on fix/font");
        assert_eq!(window.said().await, "Check on fix/font failed after 3m 10s");
        assert_eq!(window.count, 1);
        assert_eq!(world.lines(), [branch, own, own, own]);
        // No request follows, and the next command clears the count.
        window.settle().await;
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        assert_eq!(world.lines(), [""; 0]);
        window.run("github-other");
        window.settle().await;
        assert_eq!(window.count, 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_visible_run_stays_current_until_its_end() {
    let world = World::new().signed_in();
    world.on(RUNS, runs(&[run(1, "in_progress", None)]));
    world.on(
        RUNS,
        runs(&[run(2, "completed", Some("success")), run(1, "completed", Some("cancelled"))]),
    );
    with(&world, async |window| {
        window.start("github-runs", "/p");
        window.settle().await;
        assert_eq!(
            window.content(),
            ["running | Fix the font | Check | fix/font | 11:55 | 5m 00s"]
        );
        // A list that nobody sees costs no request.
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        assert_eq!(world.lines().len(), 1);
        window.look(LIST);
        // The wait for a request starts with the next message.
        tokio::time::sleep(std::time::Duration::from_secs(16)).await;
        window.settle().await;
        assert_eq!(world.lines(), [RUNS]);
        let results: Vec<_> = window.content().iter().map(|line| line[..6].to_owned()).collect();
        assert_eq!(results, ["passed", "cancel"]);
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        assert_eq!(world.lines(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_token_is_checked_before_the_keyring_gets_it() {
    let world = World::new();
    world.on("GET /user", refused(401, "Bad credentials"));
    world.on("GET /user", ok(&user("ada")));
    with(&world, async |window| {
        window.run("github-sign-in");
        window.typed("Enter a token").await;
        assert_eq!(window.answer(Some(Answer::Hidden("a b".into()))).await.1, Form::Hidden);
        assert_eq!(window.said().await, "This is not a token of GitHub");
        window.run("github-sign-in");
        window.typed("Enter a token").await;
        window.answer(Some(Answer::Hidden("old".into()))).await;
        let refused = "GitHub does not accept the token. M-x github-sign-in replaces it";
        assert_eq!(window.said().await, refused);
        assert_eq!(*world.token.borrow(), None);
        window.run("github-sign-in");
        window.typed("Create a token for your repositories").await;
        let page = window.browsed().await;
        assert!(
            page.starts_with("https://github.com/settings/personal-access-tokens/new?"),
            "{page}"
        );
        assert!(!page.contains(' '));
        window.answer(Some(Answer::Hidden(" new\n".into()))).await;
        assert_eq!(window.said().await, "Signed in to GitHub as ada");
        assert_eq!(world.token.borrow().as_deref(), Some("new"));
        window.run("github-sign-out");
        let left = "The token is deleted here. On GitHub, it stays valid until you delete it";
        assert_eq!(window.said().await, left);
        assert_eq!(*world.token.borrow(), None);
    })
    .await;
    assert_eq!(world.lines(), ["GET /user"; 2]);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_has_a_reason_for_the_user() {
    let limited = |code| {
        let reply = refused(code, "API rate limit exceeded for 192.0.2.1");
        reply
            .header("X-RateLimit-Remaining", "0")
            .header("X-RateLimit-Reset", &(NOW + 600).to_string())
    };
    let cases = [
        (
            limited(403),
            "GitHub accepts more requests in 10 minutes. M-x github-sign-in allows more",
        ),
        (
            refused(429, "Slow").header("Retry-After", "60"),
            "GitHub accepts more requests in 60 seconds",
        ),
        (
            refused(404, "Not Found"),
            "GitHub does not have this, or needs a token for it. M-x github-sign-in adds one",
        ),
        (refused(503, "a\nb"), "GitHub refused this (503): a b"),
        (text("<html>"), "GitHub returned something that this version cannot read"),
    ];
    for (reply, expected) in cases {
        let world = World::new();
        world.on(PULLS, reply);
        with(&world, async |window| {
            window.start("github-pull-requests", "/p");
            let said = window.said().await;
            // The clock of the test can be a second later.
            assert_eq!(said.replace("in 11 minutes", "in 10 minutes"), expected);
            window.settle().await;
            assert_eq!(window.shown, None);
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn changes_and_logs_need_a_token() {
    let world = World::new();
    world.on(RUNS, runs(&[run(1, "completed", Some("failure"))]));
    world.on("GET /repos/ada/tool/actions/runs/1", ok(&run(1, "completed", Some("failure"))));
    let jobs = json!({ "jobs": [job(6, "linux", "completed", Some("failure"))] });
    world.on("GET /repos/ada/tool/actions/runs/1/jobs?per_page=100", ok(&jobs));
    with(&world, async |window| {
        open_issue(&world, window).await;
        window.inputs.insert(THREAD, "A".into());
        window.at("github-comment", "");
        let needed = "GitHub needs a token for this. M-x github-sign-in adds one";
        assert_eq!(window.said().await, needed);
        window.start("github-runs", "/p");
        window.settle().await;
        window.at("github-open", "Fix");
        window.settle().await;
        world.lines();
        window.at("github-log", "linux");
        let needed = "GitHub needs a token for a log. M-x github-sign-in adds one";
        assert_eq!(window.said().await, needed);
        assert_eq!(world.lines(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn another_repository_is_typed_and_remembered() {
    let world = World::new();
    world.file("/p/.git/config", "[remote \"origin\"]\n\turl = https://example.com/a/b\n");
    world.on(&PULLS.replace("ada/tool", "rust-lang/rust"), ok(&json!([])));
    with(&world, async |window| {
        window.start("github-pull-requests", "/p/a.rs");
        let (label, form) = window.typed("no name").await;
        assert_eq!(
            (label.as_str(), form),
            ("Repository (owner/name): ", Form::Recall { earlier: vec![] })
        );
        assert_eq!(window.said().await, "Type a name such as rust-lang/rust");
        window.run("github-repository");
        window.typed("https://github.com/rust-lang/rust").await;
        window.settle().await;
        assert_eq!(window.status(), "rust-lang/rust, open pull requests");
        window.run("github-repository");
        let (_, form) = window.answer(None).await;
        assert_eq!(form, Form::Recall { earlier: vec!["rust-lang/rust".into()] });
        window.settle().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_window_and_a_narrow_one_get_all_views() {
    let world = World::new();
    with(&world, async |window| {
        open_issue(&world, window).await;
        window.attach(30);
        window.settle().await;
        assert_eq!(window.views.len(), 2);
        window.shown = Some(LIST);
        assert_eq!(window.content(), ["#7 | The font is wrong | bug"]);
        window.tell(ToPlugin::Resized { width: 100 });
        window.settle().await;
        assert_eq!(trimmed(&window.content()[0]), "#7 The font is wrong bug ben 11:58");
        window.tell(ToPlugin::Closed { view: THREAD });
        window.at("github-open", "#7");
        window.settle().await;
        // The input of a closed view must not come back in another one.
        assert_eq!(window.shown, Some(ViewId(11)));
    })
    .await;
}
