//! The things that the API of GitHub returns.

use jiff::Timestamp;
use serde::{Deserialize, Deserializer};

/// A person or a program. A deleted account is `None` in the other types.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct User {
    pub login: String,
}

/// Returns the name for the window. GitHub also shows the posts of deleted accounts as `ghost`.
pub fn login(user: Option<&User>) -> &str {
    user.map_or("ghost", |user| &user.login)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    pub name: String,
}

/// An issue. GitHub also returns each pull request as one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub user: Option<User>,
    #[serde(default)]
    pub labels: Vec<Label>,
    /// `open` or `closed`.
    pub state: String,
    pub state_reason: Option<String>,
    #[serde(deserialize_with = "second")]
    pub created_at: i64,
    #[serde(deserialize_with = "second")]
    pub updated_at: i64,
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    pub pull_request: Option<Link>,
}

/// The part of an issue that is only there for a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Link {
    pub merged_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub user: Option<User>,
    #[serde(default)]
    pub labels: Vec<Label>,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    pub merged_at: Option<String>,
    #[serde(deserialize_with = "second")]
    pub updated_at: i64,
    pub head: Branch,
    pub base: Branch,
    /// The size of the change is not a part of a list.
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changed_files: u64,
    /// `None` until GitHub has compared the branches.
    pub mergeable: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Branch {
    /// The owner and the name, such as `ada:fix`.
    pub label: String,
    #[serde(rename = "ref")]
    pub name: String,
    pub sha: String,
}

/// The state of an issue or a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
    /// Closed without a solution.
    NotPlanned,
}

impl State {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::NotPlanned => "not planned",
        }
    }

    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

/// An issue or a pull request in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub labels: Vec<String>,
    pub state: State,
    pub updated: i64,
}

fn state(state: &str, is_draft: bool, is_merged: bool, reason: Option<&str>) -> State {
    match (state, is_draft) {
        _ if is_merged => State::Merged,
        ("open", true) => State::Draft,
        ("open", false) => State::Open,
        _ if reason == Some("not_planned") => State::NotPlanned,
        _ => State::Closed,
    }
}

impl Issue {
    pub fn state(&self) -> State {
        let is_merged = self.pull_request.as_ref().is_some_and(|link| link.merged_at.is_some());
        state(&self.state, self.draft, is_merged, self.state_reason.as_deref())
    }

    pub fn entry(self) -> Entry {
        let state = self.state();
        Entry {
            number: self.number,
            author: login(self.user.as_ref()).to_owned(),
            title: self.title,
            labels: self.labels.into_iter().map(|label| label.name).collect(),
            state,
            updated: self.updated_at,
        }
    }
}

impl Pull {
    pub fn entry(self) -> Entry {
        let state = state(&self.state, self.draft, self.merged_at.is_some(), None);
        Entry {
            number: self.number,
            author: login(self.user.as_ref()).to_owned(),
            title: self.title,
            labels: self.labels.into_iter().map(|label| label.name).collect(),
            state,
            updated: self.updated_at,
        }
    }
}

/// The results of a search.
#[derive(Clone, Debug, Deserialize)]
pub struct Found {
    pub items: Vec<Issue>,
}

/// A comment on an issue or a pull request, or on a line of a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Comment {
    pub id: u64,
    pub user: Option<User>,
    pub body: Option<String>,
    #[serde(deserialize_with = "second")]
    pub created_at: i64,
    /// The file and the line, if the comment is on one.
    pub path: Option<String>,
    pub line: Option<u64>,
    pub original_line: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Review {
    pub id: u64,
    pub user: Option<User>,
    pub body: Option<String>,
    /// Such as `APPROVED`. A pending one is visible only to its author.
    pub state: String,
    #[serde(default, deserialize_with = "maybe_second")]
    pub submitted_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Runs {
    pub workflow_runs: Vec<Run>,
}

/// A run of a workflow.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Run {
    pub id: u64,
    pub name: Option<String>,
    pub display_title: Option<String>,
    pub head_branch: Option<String>,
    pub head_sha: String,
    pub event: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub actor: Option<User>,
    #[serde(deserialize_with = "second")]
    pub created_at: i64,
    #[serde(default, rename = "run_started_at", deserialize_with = "maybe_second")]
    pub start: Option<i64>,
    #[serde(deserialize_with = "second")]
    pub updated_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Jobs {
    pub jobs: Vec<Job>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    #[serde(default, deserialize_with = "maybe_second")]
    pub started_at: Option<i64>,
    #[serde(default, deserialize_with = "maybe_second")]
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Step {
    pub name: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
}

/// The result of a run, a job or a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Waiting,
    Running,
    Passed,
    Failed,
    Canceled,
    Skipped,
    /// A maintainer must approve the run first. This is common for the first change of a person.
    Blocked,
}

impl Outcome {
    pub fn of(status: Option<&str>, conclusion: Option<&str>) -> Self {
        match (status, conclusion) {
            (Some("completed"), Some("success")) => Self::Passed,
            (Some("completed"), Some("cancelled")) => Self::Canceled,
            (Some("completed"), Some("skipped" | "neutral" | "stale")) => Self::Skipped,
            (Some("completed"), Some("action_required")) => Self::Blocked,
            // Such as `timed_out` and `startup_failure`.
            (Some("completed"), _) => Self::Failed,
            (Some("in_progress"), _) => Self::Running,
            _ => Self::Waiting,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Skipped => "skipped",
            Self::Blocked => "blocked",
        }
    }

    pub const fn is_over(self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }
}

impl Run {
    pub fn outcome(&self) -> Outcome {
        Outcome::of(self.status.as_deref(), self.conclusion.as_deref())
    }

    /// Returns the name of the workflow.
    pub fn workflow(&self) -> &str {
        self.name.as_deref().unwrap_or("CI")
    }

    pub fn title(&self) -> &str {
        self.display_title.as_deref().unwrap_or_else(|| self.workflow())
    }

    pub fn branch(&self) -> &str {
        self.head_branch.as_deref().unwrap_or_default()
    }

    /// Returns the seconds until the end, or until `now`.
    pub fn duration(&self, now: i64) -> i64 {
        let start = self.start.unwrap_or(self.created_at);
        let end = if self.outcome().is_over() { self.updated_at } else { now };
        (end - start).max(0)
    }
}

impl Job {
    pub fn outcome(&self) -> Outcome {
        Outcome::of(self.status.as_deref(), self.conclusion.as_deref())
    }

    pub fn duration(&self, now: i64) -> Option<i64> {
        let end = if self.outcome().is_over() { self.completed_at? } else { now };
        Some((end - self.started_at?).max(0))
    }
}

impl Step {
    pub fn outcome(&self) -> Outcome {
        Outcome::of(self.status.as_deref(), self.conclusion.as_deref())
    }
}

/// Formats a number of seconds, such as `5m 10s`.
pub fn duration(seconds: i64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {seconds:02}s"),
        _ => format!("{hours}h {minutes:02}m"),
    }
}

/// Reads a time such as `2026-12-26T09:54:35Z` as seconds since 1970.
fn second<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    Ok(maybe_second(deserializer)?.unwrap_or_default())
}

fn maybe_second<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    let text = Option::<String>::deserialize(deserializer)?;
    Ok(text.and_then(|text| text.parse::<Timestamp>().ok()).map(Timestamp::as_second))
}
