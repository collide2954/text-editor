//! The view with the jobs of a CI run.

use text_editor_interface::clock::Clock;
use text_editor_interface::http::Url;
use text_editor_interface::text::{cut, length, plain_name};
use text_editor_interface::{
    FromPlugin, Line, Mirror, Piece, Tone, View, ViewId, cell, keys, skeleton,
};

use super::list::{GAP, INDENT, tone};
use crate::model::{Job, Outcome, Run, duration, login};
use crate::remote::Repository;

pub const VIEW: ViewId = ViewId(2);
/// The number of cells for the result of a job, such as `canceled`.
const RESULT: usize = 8;
/// The usual width of the name of a job.
const NAME: usize = 24;

const KEYS: [(&str, &str); 6] = [
    ("RET", "log of the job"),
    ("g", "read again"),
    ("b", "browser"),
    ("w", "report the end"),
    ("R", "run failed jobs again"),
    ("k", "cancel the run"),
];

/// A CI run with its jobs.
#[derive(Debug)]
pub struct Ci {
    pub repository: Repository,
    pub run: Run,
    /// The jobs, or `None` before the answer of GitHub.
    pub jobs: Option<Vec<Job>>,
    /// Whether the cursor was at a job since the view has opened.
    is_placed: bool,
    mirror: Mirror,
}

impl Ci {
    pub fn new(repository: Repository, run: Run) -> Self {
        Self { repository, run, jobs: None, is_placed: false, mirror: Mirror::default() }
    }

    /// Changes the content, and keeps the view.
    pub fn fill(&mut self, run: Run, jobs: Vec<Job>) {
        (self.run, self.jobs) = (run, Some(jobs));
    }

    pub fn job(&self, item: Option<u64>) -> Option<&Job> {
        self.jobs.iter().flatten().find(|job| Some(job.id) == item)
    }

    pub fn forget(&mut self) {
        (self.mirror, self.is_placed) = (Mirror::default(), false);
    }

    /// Returns the messages that show the present state in a window with this width.
    pub fn draw(&mut self, clock: &Clock, width: usize) -> Vec<FromPlugin> {
        let (run, now) = (&self.run, clock.now());
        let mut lines = keys::lines(&KEYS, width);
        lines.push(Line::default());
        let mut add = |text: String, tone| {
            let pieces = vec![Piece::new(INDENT, cut(&text, width.saturating_sub(INDENT)), tone)];
            lines.push(Line { pieces, ..Line::default() });
        };
        add(plain_name(run.title()), Tone::Head);
        let by = login(run.actor.as_ref());
        let commit = run.head_sha.get(..7).unwrap_or(&run.head_sha);
        let start = clock.when(run.created_at);
        let source = format!("{} on {} ({commit}) by {by}, {start}", run.event, run.branch());
        add(plain_name(&source), Tone::Quiet);
        let outcome = run.outcome();
        let time = duration(run.duration(now));
        let result = match outcome {
            Outcome::Blocked => "waits for the approval of a maintainer".to_owned(),
            outcome => format!("{}, {time}", outcome.name()),
        };
        add(plain_name(&format!("{} {result}", run.workflow())), tone(outcome));
        if self.jobs.as_ref().is_some_and(Vec::is_empty) && outcome == Outcome::Failed {
            add("GitHub ended the run before its first job".into(), Tone::Quiet);
        }
        lines.push(Line::default());
        let name = INDENT + RESULT + GAP;
        let bars = || skeleton::lines(&[(INDENT, RESULT), (name, NAME)], skeleton::ROWS / 2);
        let lines_of =
            |jobs: &Vec<Job>| jobs.iter().flat_map(|job| job_lines(job, now, width)).collect();
        let jobs: Vec<_> = self.jobs.as_ref().map_or_else(bars, lines_of);
        // The first failed job is the one that the user looks for.
        let first = |outcome: Option<Outcome>| {
            let mut all = self.jobs.iter().flatten();
            let own = all.find(|job| outcome.is_none_or(|own| job.outcome() == own))?;
            jobs.iter().position(|line| line.item == Some(own.id))
        };
        let place = first(Some(Outcome::Failed)).or_else(|| first(None)).unwrap_or(0) + lines.len();
        lines.extend(jobs);
        let view = View {
            id: VIEW,
            name: "*CI run*".into(),
            kind: "github-run".into(),
            status: plain_name(&format!(
                "{}, {} {}",
                self.repository,
                run.workflow(),
                outcome.name()
            )),
            is_unfinished: false,
            lines,
            input: None,
        };
        let mut messages = self.mirror.update(view);
        if !self.is_placed {
            self.is_placed = self.jobs.is_some();
            let line = u32::try_from(place).unwrap_or(0);
            messages.push(FromPlugin::Go { view: VIEW, line, cell: cell(INDENT) });
        }
        messages
    }
}

/// Returns the line of a job, and those of its steps if one of them needs attention.
fn job_lines(job: &Job, now: i64, width: usize) -> Vec<Line> {
    let outcome = job.outcome();
    let time = job.duration(now).map_or_default(duration);
    let mut lines = vec![(INDENT, outcome, job.name.as_str(), time)];
    let steps = job.steps.iter().map(|step| (step.outcome(), step.name.as_str()));
    let steps = steps.filter(|(outcome, _)| matches!(outcome, Outcome::Failed | Outcome::Running));
    lines
        .extend(steps.map(|(outcome, name)| (INDENT + RESULT + GAP, outcome, name, String::new())));
    let line = |(start, outcome, name, time): (usize, Outcome, &str, String)| {
        let at = start + RESULT + GAP;
        let name = cut(&plain_name(name), width.saturating_sub(at).max(RESULT));
        let after = at + length(&name) + GAP;
        let mut pieces = vec![
            Piece::new(start, outcome.name(), tone(outcome)),
            Piece::new(at, name, Tone::Plain),
        ];
        if !time.is_empty() && after + length(&time) <= width {
            pieces.push(Piece::new(after, time, Tone::Quiet));
        }
        Line { pieces, item: Some(job.id), strip: None }
    };
    lines.into_iter().map(line).collect()
}

/// A run whose end the user wants to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watched {
    pub repository: Repository,
    pub id: u64,
}

/// Returns the address of the page of a run or of one of its jobs.
pub fn page(repository: &Repository, run: u64, job: Option<u64>) -> String {
    let job = job.map_or_default(|job| format!("/job/{job}"));
    format!("https://github.com/{repository}/actions/runs/{run}{job}")
}

/// Returns the query for the CI runs of a repository.
pub fn runs(repository: &Repository, query: &[(&str, &str)]) -> Result<Url, String> {
    crate::api::Api::url(&format!("/repos/{repository}/actions/runs"), query)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_run_explains_each_of_its_keys() {
        let mut own = super::super::tests::keys_of("github-run");
        let mut keys = super::KEYS.map(|(key, _)| key);
        own.sort_unstable();
        keys.sort_unstable();
        assert_eq!(own, keys);
    }
}
