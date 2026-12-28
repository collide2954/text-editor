//! The view with an issue or a pull request, its comments and an input for a new one.

use text_editor_interface::clock::Clock;
use text_editor_interface::text::{plain, plain_name, wrap};
use text_editor_interface::{
    FromPlugin, Input, Line, Mirror, Piece, Tone, View, ViewId, keys, skeleton,
};

use super::list::{INDENT, tone};
use crate::body;
use crate::model::{Comment, Issue, Outcome, Pull, Review, Run, login};
use crate::remote::Repository;

/// The usual widths of a title, of the line below it and of the text.
const TITLE: usize = 36;
const SOURCE: usize = 48;
const BODY: usize = 72;
/// The prompt of the input.
const PROMPT: &str = "> ";
/// The keys above an issue. A pull request also has the last ones.
const KEYS: [(&str, &str); 6] = [
    ("C-c C-c", "send the comment"),
    ("C-c C-k", "close or open again"),
    ("C-c C-l", "read again"),
    ("C-c C-b", "browser"),
    ("C-c C-d", "changes"),
    ("C-c C-r", "CI runs"),
];

/// A comment, a review or a remark on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    /// The item of its lines.
    item: u64,
    author: String,
    second: i64,
    /// The dimmed words after the time, such as `approved`.
    note: String,
    body: String,
}

impl Post {
    pub fn comment(comment: Comment) -> Self {
        let note = comment.path.as_ref().map(|path| {
            let line = comment.line.or(comment.original_line);
            line.map_or_else(|| format!("on {path}"), |line| format!("on {path}, line {line}"))
        });
        // The IDs of the kinds count separately.
        let kind = u64::from(note.is_some());
        Self {
            item: comment.id.wrapping_mul(4).wrapping_add(kind),
            author: login(comment.user.as_ref()).to_owned(),
            second: comment.created_at,
            note: note.unwrap_or_default(),
            body: comment.body.unwrap_or_default(),
        }
    }

    /// Returns a review, or `None` if it only holds remarks on lines, or if it is not sent yet.
    fn review(review: Review) -> Option<Self> {
        let body = review.body.unwrap_or_default();
        let note = match review.state.as_str() {
            "APPROVED" => "approved",
            "CHANGES_REQUESTED" => "requested changes",
            "DISMISSED" => "review dismissed",
            _ if body.trim().is_empty() => return None,
            _ => "reviewed",
        };
        Some(Self {
            item: review.id.wrapping_mul(4).wrapping_add(2),
            author: login(review.user.as_ref()).to_owned(),
            second: review.submitted_at?,
            note: note.into(),
            body,
        })
    }
}

/// What the list already tells about an issue or a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub number: u64,
    /// The title, or nothing if the user has typed the number.
    pub title: String,
    pub is_pull: bool,
}

/// The content of an issue or a pull request.
#[derive(Clone, Debug)]
pub struct Contents {
    pub issue: Issue,
    pub pull: Option<Pull>,
    /// The comments in the order of their times.
    pub posts: Vec<Post>,
    /// The CI runs of the last commit.
    pub runs: Vec<Run>,
}

impl Contents {
    pub fn new(issue: Issue, comments: Vec<Comment>) -> Self {
        let posts = comments.into_iter().map(Post::comment).collect();
        Self { issue, pull: None, posts, runs: Vec::new() }
    }

    pub fn add_pull(&mut self, pull: Pull, reviews: Vec<Review>, remarks: Vec<Comment>) {
        self.pull = Some(pull);
        self.posts.extend(reviews.into_iter().filter_map(Post::review));
        self.posts.extend(remarks.into_iter().map(Post::comment));
        self.posts.sort_by_key(|post| post.second);
    }

    pub fn known(&self) -> Known {
        let is_pull = self.issue.pull_request.is_some();
        Known { number: self.issue.number, title: self.issue.title.clone(), is_pull }
    }
}

#[derive(Debug)]
pub struct Thread {
    pub view: ViewId,
    pub repository: Repository,
    pub known: Known,
    /// The content, or `None` before the answer of GitHub.
    pub contents: Option<Contents>,
    /// Whether a comment is on its way.
    pub is_sending: bool,
    mirror: Mirror,
}

impl Thread {
    pub fn new(view: ViewId, repository: Repository, known: Known) -> Self {
        let mirror = Mirror::default();
        Self { view, repository, known, contents: None, is_sending: false, mirror }
    }

    /// Changes the content, and keeps the view.
    pub fn fill(&mut self, contents: Contents) {
        (self.known, self.contents) = (contents.known(), Some(contents));
    }

    pub const fn number(&self) -> u64 {
        self.known.number
    }

    /// Returns the words for this kind of thread.
    const fn kind(&self) -> &'static str {
        if self.known.is_pull { "pull request" } else { "issue" }
    }

    pub fn is(&self, repository: &Repository, number: u64) -> bool {
        self.repository == *repository && self.number() == number
    }

    pub fn forget(&mut self) {
        self.mirror = Mirror::default();
    }

    /// Returns the messages that show the present state in a window with this width.
    pub fn draw(&mut self, clock: &Clock, width: usize) -> Vec<FromPlugin> {
        let state = self.contents.as_ref().map(|contents| contents.issue.state());
        let status = state.map_or_default(|state| format!("{} ", state.name())) + self.kind();
        let view = View {
            id: self.view,
            name: format!("*{}#{}*", self.repository, self.number()),
            kind: "github-thread".into(),
            status: if self.is_sending { "sending the comment".into() } else { status },
            is_unfinished: self.is_sending,
            lines: self.lines(clock, width),
            input: Some(Input { prompt: PROMPT.into(), text: String::new() }),
        };
        let mut messages = self.mirror.update(view);
        if matches!(&*messages, [FromPlugin::Open(_)]) {
            messages.push(FromPlugin::Go { view: self.view, line: 0, cell: 0 });
        }
        messages
    }

    fn lines(&self, clock: &Clock, width: usize) -> Vec<Line> {
        let count = if self.known.is_pull { KEYS.len() } else { 4 };
        let mut lines = keys::lines(&KEYS[..count], width);
        lines.push(Line::default());
        let cells = width.saturating_sub(INDENT).max(20);
        let Some(Contents { issue, pull, posts, runs }) = &self.contents else {
            lines.extend(self.bars(cells));
            return lines;
        };
        let state = issue.state();
        let mut add = |text: &str, tone| {
            let text = wrap(&plain(text), cells).into_iter();
            lines.extend(text.map(|text| Line {
                pieces: vec![Piece::new(INDENT, text, tone)],
                ..Line::default()
            }));
        };
        add(&plain_name(&issue.title), Tone::Head);
        let author = login(issue.user.as_ref());
        let when = clock.when(issue.created_at);
        let name = format!("{} {} #{}", state.name(), self.kind(), issue.number);
        add(&format!("{name} by {author}, {when}"), Tone::Quiet);
        if let Some(Pull { head, base, additions, deletions, changed_files, mergeable, .. }) = pull
        {
            let files = if *changed_files == 1 { "file" } else { "files" };
            let size = format!("+{additions} -{deletions} in {changed_files} {files}");
            add(&format!("{} into {}, {size}", head.label, base.name), Tone::Quiet);
            if state.is_open() && *mergeable == Some(false) {
                add(&format!("There are conflicts with {}", base.name), Tone::Wrong);
            }
        }
        let labels: Vec<_> = issue.labels.iter().map(|label| label.name.as_str()).collect();
        if !labels.is_empty() {
            add(&format!("labels: {}", plain_name(&labels.join(", "))), Tone::Quiet);
        }
        for outcome in
            [Outcome::Failed, Outcome::Blocked, Outcome::Running, Outcome::Waiting, Outcome::Passed]
        {
            let own = runs.iter().filter(|run| run.outcome() == outcome);
            let mut names: Vec<_> = own.map(Run::workflow).collect();
            // A workflow can run for a push and for the pull request.
            names.sort_unstable();
            names.dedup();
            if !names.is_empty() {
                add(
                    &format!("CI {}: {}", outcome.name(), plain_name(&names.join(", "))),
                    tone(outcome),
                );
            }
        }
        let text = issue.body.as_deref().unwrap_or_default();
        let own = body::lines(text, INDENT, width);
        if !own.is_empty() {
            lines.push(Line::default());
            lines.extend(own);
        }
        for post in posts {
            lines.push(Line::default());
            let when = clock.when(post.second);
            let note = [when, plain_name(&post.note)].join(" ");
            let author = plain_name(&post.author);
            let after = INDENT + text_editor_interface::text::length(&author) + 2;
            let pieces = vec![
                Piece::new(INDENT, author, Tone::Head),
                Piece::new(after, note.trim_end(), Tone::Quiet),
            ];
            let head = Line { pieces, ..Line::default() };
            let own = [head].into_iter().chain(body::lines(&post.body, INDENT * 2, width));
            lines.extend(own.map(|line| Line { item: Some(post.item), ..line }));
        }
        lines.push(Line::default());
        lines
    }

    /// Returns the title, and bars for the rest of the content.
    fn bars(&self, cells: usize) -> Vec<Line> {
        let title = wrap(&plain_name(&self.known.title), cells).into_iter();
        let mut lines: Vec<_> = title
            .filter(|text| !text.is_empty())
            .map(|text| vec![Piece::new(INDENT, text, Tone::Head)])
            .map(|pieces| Line { pieces, ..Line::default() })
            .collect();
        let bar = |usual: usize| vec![skeleton::piece(INDENT, usual.min(cells))];
        if lines.is_empty() {
            lines.push(Line { pieces: bar(TITLE), ..Line::default() });
        }
        lines.push(Line { pieces: bar(SOURCE), ..Line::default() });
        lines.push(Line::default());
        lines.extend(skeleton::lines(&[(INDENT, cells.min(BODY))], skeleton::ROWS / 2));
        lines.push(Line::default());
        lines
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_thread_explains_each_of_its_keys() {
        let mut own = super::super::tests::keys_of("github-thread");
        let mut keys = super::KEYS.map(|(key, _)| key);
        own.sort_unstable();
        keys.sort_unstable();
        assert_eq!(own, keys);
    }
}
