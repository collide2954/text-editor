use text_editor_kernel::{Fault, Output};
use text_editor_protocol::{ResultKind, ResultLine};

/// A longer result shows its first and its last lines, so that it fits on a screen.
const FIRST: usize = 20;
const LAST: usize = 9;
/// Longer lines are cut, in characters.
const LONGEST: usize = 1000;

/// What a run has given, as the lines below its cell.
pub fn lines(outputs: &[Output]) -> Vec<ResultLine> {
    let mut lines: Vec<_> = outputs.iter().flat_map(output).collect();
    if lines.len() > FIRST + 1 + LAST {
        let left_out = FIRST..lines.len() - LAST;
        let count = left_out.len();
        lines.splice(left_out, [note(format!("{count} more lines"))]);
    }
    lines
}

pub fn note(text: impl Into<String>) -> ResultLine {
    line(&text.into(), ResultKind::Note)
}

fn output(output: &Output) -> Vec<ResultLine> {
    match output {
        Output::Text { text, lost, .. } => {
            let gone = (*lost > 0).then(|| note(format!("{lost} earlier lines are gone")));
            gone.into_iter().chain(plain(text)).collect()
        }
        Output::Fault(fault) => trace(fault),
        Output::Shown(shown) => plain(&shown.text).collect(),
    }
}

fn plain(text: &str) -> impl Iterator<Item = ResultLine> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n').map(|text| line(text, ResultKind::Output))
}

/// The way to an error, and then the error itself, which has the color of one.
fn trace(fault: &Fault) -> Vec<ResultLine> {
    let Fault { name, value, trace } = fault;
    let mut way: Vec<_> = trace.trim_end().lines().collect();
    // The first line of IPython is a rule.
    if way.first().is_some_and(|first| first.chars().all(|character| character == '-')) {
        way.remove(0);
    }
    let error = way.iter().rposition(|line| {
        line.strip_prefix(name.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    });
    let error: Vec<_> = way.split_off(error.unwrap_or(way.len()));
    let mut error = error.join("\n");
    if error.is_empty() {
        error = if value.is_empty() { name.clone() } else { format!("{name}: {value}") };
    }
    let way = way.into_iter().map(|text| line(text, ResultKind::Output));
    way.chain(error.lines().map(|text| line(text, ResultKind::Error))).collect()
}

fn line(text: &str, kind: ResultKind) -> ResultLine {
    ResultLine { text: text.chars().take(LONGEST).collect(), kind }
}

#[cfg(test)]
mod tests {
    use text_editor_kernel::{Form, Shown};

    use super::*;

    fn text(text: &str) -> Output {
        Output::Text { text: text.into(), is_error: false, lost: 0 }
    }

    /// The lines with a sign for their kind.
    fn shown(outputs: &[Output]) -> Vec<String> {
        let sign = |line: ResultLine| match line.kind {
            ResultKind::Output => line.text,
            ResultKind::Error => format!("! {}", line.text),
            ResultKind::Note => format!("# {}", line.text),
        };
        lines(outputs).into_iter().map(sign).collect()
    }

    #[test]
    fn printed_text_and_values_follow_each_other() {
        let value = Output::Shown(Shown { text: "a  b\n1  2".into(), form: Form::Text });
        assert_eq!(shown(&[text("x\n\ny\n"), value]), ["x", "", "y", "a  b", "1  2"]);
        assert_eq!(shown(&[text("\n")]), [""]);
        assert_eq!(lines(&[]), []);
    }

    #[test]
    fn a_long_result_shows_its_start_and_its_end() {
        let all: Vec<_> = (0..30).map(|number| number.to_string()).collect();
        assert_eq!(shown(&[text(&all.join("\n"))]), all);
        let more: Vec<_> = (0..100).map(|number| number.to_string()).collect();
        let shown = shown(&[text(&more.join("\n"))]);
        assert_eq!(shown.len(), 30);
        assert_eq!(shown[19..22], ["19", "# 71 more lines", "91"]);
        let long = lines(&[text(&"é".repeat(5000))]);
        assert_eq!(long[0].text.chars().count(), LONGEST);
        let lost = Output::Text { text: "z".into(), is_error: false, lost: 7 };
        assert_eq!(lines(&[lost])[0], note("7 earlier lines are gone"));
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
    }
}
