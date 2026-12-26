use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use text_editor_interface::Tone;

use crate::kernel::{Fault, Form, LARGEST, Output, Picture, PlotKind, Shown, Table};

/// Number of lines that are shown at the start and at the end of a longer text or table.
const FIRST: usize = 20;
const LAST: usize = 9;
/// The name of a plot that reacts to the pointer in a browser.
const PLOT: &str = "Interactive plot";
/// Maximum number of parts of a result.
const MOST: usize = 200;
/// Maximum number of characters in a line.
const LONGEST: usize = 1000;
pub const MEGABYTE: usize = 1024 * 1024;

/// A part of a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Line {
        text: String,
        tone: Tone,
    },
    Table(Table),
    Picture(Picture),
    /// An output that a browser can show, with the name of its kind.
    Page(&'static str, Page),
}

/// The outputs of a run, in the form in which the window shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub parts: Vec<Part>,
    /// Is the same for outputs with the same text. It ignores pictures and plots, so that a render
    /// can have others.
    pub digest: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Html(Arc<str>),
    /// A plot as JSON, which its library converts to a page.
    Plot(PlotKind, Arc<str>),
}

impl Contents {
    pub fn new(outputs: &[Output]) -> Self {
        let (mut parts, mut digest) = (Vec::new(), DefaultHasher::new());
        for output in outputs {
            add(output, &mut parts, &mut digest);
        }
        let parts = shorten(parts, MOST - 1 - LAST)
            .into_iter()
            .map(|part| part.unwrap_or_else(|count| note(format!("{count} more lines"))));
        Self { parts: parts.collect(), digest: digest.finish() }
    }

    pub fn note(text: impl Into<String>) -> Self {
        Self { parts: vec![note(text)], ..Self::default() }
    }

    /// Returns about how many bytes the contents need.
    pub fn weight(&self) -> usize {
        let weight = |part: &Part| match part {
            Part::Line { text, .. } => text.len(),
            Part::Table(table) => table.weight(),
            Part::Picture(picture) => picture.bytes.len(),
            Part::Page(_, Page::Html(text) | Page::Plot(_, text)) => text.len(),
        };
        self.parts.iter().map(weight).sum()
    }
}

fn add(output: &Output, parts: &mut Vec<Part>, digest: &mut DefaultHasher) {
    match output {
        Output::Text { text, lost, .. } => {
            if *lost > 0 {
                parts.push(note(format!("The first {lost} lines were dropped")));
            }
            print(text, parts, digest);
        }
        Output::Fault(fault) => {
            (&fault.name, &fault.value).hash(digest);
            parts.extend(lines(trace(fault)));
        }
        Output::Shown(Shown { text, form }) => show(text, form, parts, digest),
        Output::LeftOut(count) => {
            count.hash(digest);
            parts.push(note(format!("{count} outputs were left out")));
        }
    }
}

fn print(text: &str, parts: &mut Vec<Part>, digest: &mut DefaultHasher) {
    if text.is_empty() {
        return;
    }
    hash(text, digest);
    let text = text.strip_suffix('\n').unwrap_or(text);
    parts.extend(lines(text.split('\n').map(|text| (text, Tone::Plain)).collect()));
}

fn show(text: &str, form: &Form, parts: &mut Vec<Part>, digest: &mut DefaultHasher) {
    match form {
        Form::Text => print(text, parts, digest),
        Form::Tables(tables) => {
            for table in tables.iter() {
                (&table.heads, &table.rows).hash(digest);
                parts.push(short(table));
            }
        }
        Form::Picture(picture) => parts.push(Part::Picture(picture.clone())),
        Form::Drawing(text) => {
            parts.push(Part::Page("SVG picture", Page::Html(Arc::clone(text))));
        }
        Form::Plot(plot) => {
            parts.push(Part::Page(PLOT, Page::Plot(plot.kind, Arc::clone(&plot.data))));
        }
        // Altair returns a page with its plot, unless the user selects another renderer.
        Form::Page(html) if html.contains("vega-embed") => {
            parts.push(Part::Page(PLOT, Page::Html(Arc::clone(html))));
        }
        Form::Page(html) => {
            print(text, parts, &mut DefaultHasher::new());
            parts.push(Part::Page("Page", Page::Html(Arc::clone(html))));
        }
        Form::TooLarge(size) => {
            let (most, size) = (LARGEST / MEGABYTE, size.div_ceil(MEGABYTE));
            let limit = format!("The editor shows outputs of up to {most} MiB");
            parts.push(note(format!("{limit}, and this one has {size} MiB")));
        }
    }
}

/// Returns a table without the rows in its middle, if it has too many.
fn short(Table { heads, rows, labels, note }: &Table) -> Part {
    let mut note = note.clone();
    let rows = if rows.len() > FIRST + 1 + LAST {
        if note.is_empty() {
            note = format!("{} rows", rows.len());
        }
        let gap = vec!["\u{2026}".to_owned(); rows[0].len()];
        [&rows[..FIRST], &[gap], &rows[rows.len() - LAST..]].concat()
    } else {
        rows.clone()
    };
    Part::Table(Table { heads: heads.clone(), rows, labels: *labels, note })
}

pub fn note(text: impl Into<String>) -> Part {
    line(&text.into(), Tone::Quiet)
}

/// Returns the first and the last of too many items, and the number of the others between them.
fn shorten<T>(mut items: Vec<T>, first: usize) -> Vec<Result<T, usize>> {
    if items.len() <= first + 1 + LAST {
        return items.into_iter().map(Ok).collect();
    }
    let end = items.split_off(items.len() - LAST);
    let count = items.len() - first;
    items.truncate(first);
    items.into_iter().map(Ok).chain([Err(count)]).chain(end.into_iter().map(Ok)).collect()
}

/// Returns the parts for lines of text.
fn lines(all: Vec<(impl AsRef<str>, Tone)>) -> impl Iterator<Item = Part> {
    shorten(all, FIRST).into_iter().map(|item| match item {
        Ok((text, tone)) => line(text.as_ref(), tone),
        Err(count) => note(format!("{count} more lines")),
    })
}

/// Returns the traceback of an error, and then its message as an error.
fn trace(fault: &Fault) -> Vec<(String, Tone)> {
    let Fault { name, value, trace } = fault;
    let mut way: Vec<_> = trace.trim_end().lines().collect();
    // The first line in IPython is a row of dashes.
    if way.first().is_some_and(|first| first.chars().all(|character| character == '-')) {
        way.remove(0);
    }
    let error = way.iter().rposition(|line| {
        line.strip_prefix(name.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    });
    let error: Vec<_> = way.split_off(error.unwrap_or(way.len()));
    let mut error = error.join("\n");
    // IPython adds a colon even to an error without a message.
    if error.is_empty() || value.is_empty() {
        error = if value.is_empty() { name.clone() } else { format!("{name}: {value}") };
    }
    let way = way.into_iter().map(|text| (text.to_owned(), Tone::Plain));
    way.chain(error.lines().map(|text| (text.to_owned(), Tone::Wrong))).collect()
}

fn line(text: &str, tone: Tone) -> Part {
    Part::Line { text: text.chars().take(LONGEST).collect(), tone }
}

/// Hashes a text without the addresses of objects, such as `0x7f3a`, which are different in each
/// Python.
fn hash(text: &str, digest: &mut DefaultHasher) {
    let mut parts = text.split("0x");
    parts.next().hash(digest);
    for part in parts {
        part.trim_start_matches(|digit: char| digit.is_ascii_hexdigit()).hash(digest);
    }
    false.hash(digest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{Picture, Plot};

    fn text(text: &str) -> Output {
        Output::Text { text: text.into(), is_error: false, lost: 0 }
    }

    fn value(text: &str, form: Form) -> Output {
        Output::Shown(Shown { text: text.into(), form })
    }

    /// The parts as text, with a prefix for errors and notes.
    fn shown(outputs: &[Output]) -> Vec<String> {
        let sign = |part: Part| match part {
            Part::Page(name, _) => format!("# {name}"),
            Part::Line { text, tone: Tone::Plain } => text,
            Part::Line { text, tone: Tone::Wrong } => format!("! {text}"),
            Part::Line { text, .. } => format!("# {text}"),
            Part::Table(table) => format!("{} rows, {}", table.rows.len(), table.note),
            Part::Picture(_) => "picture".into(),
        };
        Contents::new(outputs).parts.into_iter().map(sign).collect()
    }

    #[test]
    fn printed_text_and_values_follow_each_other() {
        let value = value("a  b\n1  2", Form::Text);
        assert_eq!(shown(&[text("x\n\ny\n"), value]), ["x", "", "y", "a  b", "1  2"]);
        assert_eq!(shown(&[text("\n")]), [""]);
        assert_eq!(Contents::new(&[]).parts, []);
    }

    #[test]
    fn a_long_text_shows_its_start_and_its_end() {
        let all: Vec<_> = (0..30).map(|number| number.to_string()).collect();
        assert_eq!(shown(&[text(&all.join("\n"))]), all);
        let more: Vec<_> = (0..100).map(|number| number.to_string()).collect();
        let parts = shown(&[text(&more.join("\n")), text("end")]);
        assert_eq!(parts.len(), 31);
        assert_eq!(parts[19..22], ["19", "# 71 more lines", "91"]);
        let long = shown(&[text(&"é".repeat(5000))]);
        assert_eq!(long[0].chars().count(), LONGEST);
        let lost = Output::Text { text: "z".into(), is_error: false, lost: 7 };
        assert_eq!(shown(&[lost])[0], "# The first 7 lines were dropped");
        let many: Vec<_> = (0..500).map(|_| value("x", Form::Text)).collect();
        assert_eq!(shown(&many).len(), MOST);
        assert_eq!(shown(&[text("a"), Output::LeftOut(3)]), ["a", "# 3 outputs were left out"]);
    }

    #[test]
    fn only_the_error_itself_has_the_color_of_an_error() {
        let fault = |name: &str, value: &str, trace: &str| {
            Output::Fault(Fault { name: name.into(), value: value.into(), trace: trace.into() })
        };
        let trace = "-----\nKeyError   Traceback (most recent call last)\nCell In[1], line 1\n----> 1 {}['a']\n\nKeyError: 'a'";
        let way = ["KeyError   Traceback (most recent call last)", "Cell In[1], line 1"];
        let rest = ["----> 1 {}['a']", "", "! KeyError: 'a'"];
        assert_eq!(shown(&[fault("KeyError", "'a'", trace)]), [&way[..], &rest[..]].concat());
        let two = shown(&[fault("E", "a\nb", "way\nE: a\nb\n")]);
        assert_eq!(two, ["way", "! E: a", "! b"]);
        assert_eq!(shown(&[fault("E", "a", "")]), ["! E: a"]);
        assert_eq!(shown(&[fault("E", "", "way")]), ["way", "! E"]);
        assert_eq!(shown(&[fault("E", "", "way\nE: ")]), ["way", "! E"]);
    }

    #[test]
    fn a_table_keeps_its_columns_and_a_part_of_its_rows() {
        let row = |number: usize| vec![number.to_string(), "x".into()];
        let table = |count: usize, note: &str| {
            let heads = vec![vec![String::new(), "a".into()]];
            let rows = (0..count).map(row).collect();
            let table = Table { heads, rows, labels: 1, note: note.into() };
            value("text", Form::Tables([table].into()))
        };
        assert_eq!(shown(&[table(30, "")]), ["30 rows, "]);
        assert_eq!(shown(&[table(50, "")]), ["30 rows, 50 rows"]);
        assert_eq!(shown(&[table(50, "9 of them")]), ["30 rows, 9 of them"]);
        let contents = Contents::new(&[table(50, "")]);
        let Part::Table(short) = &contents.parts[0] else { panic!() };
        assert_eq!(
            (short.labels, &short.rows[20][0], &short.rows[21][0]),
            (1, &"…".into(), &"41".into())
        );
        // The digest includes the rows that are not shown.
        assert_ne!(contents.digest, Contents::new(&[table(51, "")]).digest);
    }

    #[test]
    fn a_plot_and_a_picture_for_the_browser_are_pages() {
        let plot = Plot { kind: PlotKind::Plotly, data: "{}".into() };
        let page = value("Chart(...)", Form::Page("<p>".into()));
        let altair: Arc<str> = "<div class=\"vega-embed\"></div>".into();
        let all = [
            value("", Form::Plot(plot)),
            page,
            value("", Form::Drawing("<svg/>".into())),
            value("alt.Chart(...)", Form::Page(Arc::clone(&altair))),
        ];
        let html = |name, text: &str| Part::Page(name, Page::Html(text.into()));
        let wanted = [
            Part::Page("Interactive plot", Page::Plot(PlotKind::Plotly, "{}".into())),
            line("Chart(...)", Tone::Plain),
            html("Page", "<p>"),
            html("SVG picture", "<svg/>"),
            html("Interactive plot", &altair),
        ];
        assert_eq!(Contents::new(&all).parts, wanted);
        assert_eq!(Contents::new(&all).digest, Contents::new(&[]).digest);
    }

    #[test]
    fn only_shown_parts_keep_their_pictures() {
        let picture =
            |number: usize| value("<Figure>", Form::Picture(Picture::new(vec![0; 1000 + number])));
        let contents = Contents::new(&[picture(0), picture(0), picture(1)]);
        let id =
            |part: &Part| if let Part::Picture(picture) = part { picture.id } else { panic!() };
        let ids: Vec<_> = contents.parts.iter().map(id).collect();
        assert!(ids[0] == ids[1] && ids[1] != ids[2]);
        assert_eq!(contents.weight(), 3001);

        let many: Vec<_> = (0..1000).map(picture).collect();
        let contents = Contents::new(&many);
        assert_eq!(contents.parts.len(), MOST);
        assert!(contents.weight() < MOST * 2000, "{}", contents.weight());
        let large = shown(&[value("", Form::TooLarge(65 * MEGABYTE - 1))]);
        assert_eq!(large, ["# The editor shows outputs of up to 64 MiB, and this one has 65 MiB"]);
    }

    #[test]
    fn a_digest_ignores_the_addresses_of_objects() {
        let digest = |text: &str| Contents::new(&[value(text, Form::Text)]).digest;
        assert_eq!(digest("<A at 0x7f3a90>, 0xff"), digest("<A at 0x>, 0x"));
        assert_ne!(digest("<A at 0x7f3a90>"), digest("<A at 0x7f3a90"));
        assert_ne!(digest("a"), digest("b"));
    }
}
