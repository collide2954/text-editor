//! Expressions that read the variables of a kernel, without names in the namespace of the user.

use serde_json::{Value, json};

use crate::kernel::{PlotKind, Table};

const SOURCE: &str = include_str!("probe.py");

/// A variable in the kernel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    /// The name of its class.
    pub kind: String,
    /// The shape of a table, the length of a list, or an empty string.
    pub size: String,
    /// The value, the columns of a table, or an empty string.
    pub value: String,
    pub is_table: bool,
}

/// Returns an expression that calls a function of `probe.py`.
fn call(function: &str, arguments: &Value) -> String {
    // A string in JSON is also one in Python.
    let source = Value::from(SOURCE);
    let arguments = Value::from(arguments.to_string());
    let builtins = "__import__('builtins')";
    format!(
        "(lambda own: ({builtins}.exec({source}, own), own['answer']({builtins}.globals(), \
         '{function}', *__import__('json').loads({arguments})))[1])({{}})"
    )
}

pub fn variables() -> String {
    call("variables", &json!([]))
}

/// Returns the expression for `count` rows of a table, or for less if they need more than about `most`
/// bytes. Each label and value has at most `width` characters.
pub fn table(name: &str, first: usize, count: usize, width: usize, most: usize) -> String {
    call("table", &json!([name, first, count, width, most]))
}

/// Returns the expression for the page of a plot, which its library makes.
pub fn plot(kind: PlotKind, data: &str) -> String {
    let kind = match kind {
        PlotKind::Plotly => "plotly",
        PlotKind::VegaLite => "altair",
    };
    call("plot", &json!([kind, data]))
}

/// Returns the result of a function of `probe.py`.
pub fn result(answer: Result<Value, String>) -> Result<Value, String> {
    let mut answer = answer?;
    match answer["error"].as_str() {
        Some(error) => Err(error.to_owned()),
        None => Ok(answer["ok"].take()),
    }
}

fn count(value: &Value) -> usize {
    value.as_u64().and_then(|count| usize::try_from(count).ok()).unwrap_or_default()
}

/// Returns the first variables, and the number of the others.
pub fn read_variables(value: &Value) -> (Vec<Variable>, usize) {
    let variable = |value: &Value| {
        let word = |index: usize| value[index].as_str().unwrap_or_default().to_owned();
        Variable {
            name: word(0),
            kind: word(1),
            size: word(2),
            value: word(3),
            is_table: value[4] == true,
        }
    };
    let variables = value["variables"].as_array().into_iter().flatten().map(variable);
    (variables.collect(), count(&value["others"]))
}

/// Returns some rows of a table, and the number of all rows.
pub fn read_rows(value: &Value) -> (Table, usize) {
    let rows = |value: &Value| {
        let words = |row: &Value| {
            let words = row.as_array().into_iter().flatten().filter_map(Value::as_str);
            words.map(str::to_owned).collect()
        };
        value.as_array().into_iter().flatten().map(words).collect()
    };
    let table = Table {
        heads: rows(&value["heads"]),
        rows: rows(&value["rows"]),
        labels: count(&value["labels"]),
        note: value["note"].as_str().unwrap_or_default().to_owned(),
    };
    (table, count(&value["count"]))
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::{env, slice};

    use super::*;

    /// Has a table without a library, in the place of polars.
    const LIBRARIES: &str = "
import sys, types

class DataFrame:
    def __init__(self, columns, rows):
        self.columns, self.rows, self.dtypes = columns, rows, ['str'] * len(columns)
        self.shape = len(rows), len(columns)

    def __getitem__(self, place):
        rows, columns = place
        return DataFrame(self.columns[columns], [row[columns] for row in self.rows[rows]])

    def iter_rows(self):
        return iter(self.rows)

sys.modules['polars'] = types.SimpleNamespace(DataFrame=DataFrame)
sys.modules['IPython'] = types.SimpleNamespace(get_ipython=lambda: None)
";

    /// Returns the answer of a real Python to an expression after some code, and its size in bytes.
    fn ask(python: &str, code: &str, expression: &str) -> (Value, usize) {
        let answer = "import json, sys; print(json.dumps(eval(sys.argv[1]).content))";
        let mut command = Command::new(python);
        let output =
            command.args(["-c", &format!("{code}\n{answer}"), expression]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let answer = serde_json::from_slice(&output.stdout).unwrap();
        (result(Ok(answer)).unwrap(), output.stdout.len())
    }

    fn python() -> &'static str {
        if cfg!(windows) { "python" } else { "python3" }
    }

    /// The table `d` has 1,000 rows and 250 columns with long labels and values.
    fn check_large_table(python: &str, code: &str) {
        let load = |first, most| {
            let (value, size) = ask(python, code, &table("d", first, 1000, 48, most));
            let (table, count) = read_rows(&value);
            assert_eq!(count, 1000);
            (table, size)
        };
        let (table, size) = load(0, 1 << 20);
        assert_eq!(table.note, "250 columns, the first 200 are shown");
        let is_short = |word: &String| word.chars().count() <= 48;
        assert!(table.heads.iter().chain(&table.rows).flatten().all(is_short));
        assert!(table.heads[0][1].ends_with('\u{2026}') && table.rows[0][1].ends_with('\u{2026}'));
        // The letters need two bytes, and six in this answer.
        let weight = 1 << 20..(1 << 20) + 200 * (24 + 2 * 50);
        let counted = table.rows.iter().flatten().map(|word| 24 + word.len()).sum::<usize>();
        assert!(weight.contains(&counted), "{counted} of {weight:?}");
        assert!(size < 4 << 20, "{size}");
        // One row always arrives, and the next load continues after the last row.
        let rows = table.rows.len();
        let (one, _) = load(rows - 1, 1);
        assert_eq!(one.rows, slice::from_ref(&table.rows[rows - 1]));
    }

    #[test]
    fn a_large_table_arrives_in_small_parts() {
        let table = "columns = ['\u{44f}' * 1000] * 250\n\
                     d = DataFrame(columns, [['\u{44f} ' * 100_000] * 250] * 1000)";
        check_large_table(python(), &format!("{LIBRARIES}{table}"));
    }

    #[test]
    #[ignore = "it needs pandas"]
    fn a_large_table_of_pandas_arrives_in_small_parts() {
        let environment = env::var("TEXT_EDITOR_PYTHON").unwrap();
        let program = if cfg!(windows) { "python.exe" } else { "bin/python" };
        let table = "import pandas\n\
                     d = pandas.DataFrame([['\u{44f} ' * 100_000] * 250] * 1000)\n\
                     d.columns = ['\u{44f}' * 1000 + str(place) for place in range(250)]";
        check_large_table(&format!("{environment}/{program}"), table);
    }

    #[test]
    fn a_value_without_a_text_does_not_hide_the_others() {
        let code = "
class Broken:
    def __str__(self):
        raise ValueError
d = DataFrame(['a'], [[10 ** 5000], [Broken()], [[1] * 10 ** 6], [b'x' * 10 ** 6], ['\\udcff']])
number = 10 ** 5000
";
        let (rows, _) =
            ask(python(), &format!("{LIBRARIES}{code}"), &table("d", 0, 1000, 12, 1000));
        let rows = read_rows(&rows).0.rows;
        let values: Vec<_> = rows.iter().map(|row| &*row[1]).collect();
        assert_eq!(
            values,
            ["<int>", "<Broken>", "[1, 1, 1, 1\u{2026}", "b'xxxxxxxxx\u{2026}", "?"]
        );
        let (list, _) = ask(python(), &format!("{LIBRARIES}{code}"), &variables());
        let (list, _) = read_variables(&list);
        let names: Vec<_> = list.iter().map(|own| (&*own.name, own.is_table)).collect();
        assert_eq!(names, [("d", true), ("number", false)]);
    }

    #[test]
    fn of_too_many_variables_the_first_ones_are_listed() {
        let code = "
sys.modules['__main__'].__dict__.update({f'v{place}': 'x' * 10 ** 6 for place in range(2500)})
globals()['n' * 1000] = DataFrame([], [])
";
        let code = format!("{LIBRARIES}{code}");
        let (list, size) = ask(python(), &code, &variables());
        let (list, others) = read_variables(&list);
        assert_eq!((list.len(), &*list[1999].name, others), (2000, "v1999", 501));
        assert!(size < 1 << 20, "{size}");
        // A table with a name that is cut cannot be opened.
        let code = code.replace("2500", "0");
        let (list, _) = read_variables(&ask(python(), &code, &variables()).0);
        assert_eq!((list[0].name.chars().count(), list[0].is_table), (200, false));
    }

    #[test]
    fn a_plot_is_a_page_of_its_library() {
        let library = "
import sys, types

class Figure:
    def to_html(self, include_plotlyjs):
        return f'{self.data} {include_plotlyjs}'

def from_json(data, skip_invalid):
    figure = Figure()
    figure.data = data
    return figure

sys.modules['plotly.io'] = types.SimpleNamespace(from_json=from_json)
sys.modules['plotly'] = types.SimpleNamespace(io=sys.modules['plotly.io'])
";
        let (page, _) = ask(python(), library, &plot(PlotKind::Plotly, "{\"a\": 1}"));
        assert_eq!(page, "{\"a\": 1} True");
    }

    #[test]
    #[ignore = "it needs altair and plotly"]
    fn the_real_libraries_make_pages() {
        let environment = env::var("TEXT_EDITOR_PYTHON").unwrap();
        let program = if cfg!(windows) { "python.exe" } else { "bin/python" };
        let python = format!("{environment}/{program}");
        let chart = json!({"data": {"values": [{"a": 1}]}, "mark": "bar"}).to_string();
        for (kind, data, library) in [
            (PlotKind::Plotly, r#"{"data": [], "layout": {}}"#, "Plotly.newPlot"),
            (PlotKind::VegaLite, &*chart, "vegaEmbed"),
        ] {
            let (page, _) = ask(&python, "", &plot(kind, data));
            assert!(page.as_str().unwrap().contains(library), "{kind:?}");
        }
    }

    #[test]
    fn an_answer_has_a_result_or_an_error() {
        let list = json!([["a", "int", "", "1", false], ["d", "DataFrame", "", "", true]]);
        let answer = json!({"ok": {"variables": list, "others": 3}});
        let (variables, others) = read_variables(&result(Ok(answer)).unwrap());
        assert_eq!(others, 3);
        let [one, other] = &variables[..] else { panic!("{variables:?}") };
        assert_eq!((&*one.name, &*one.kind, &*one.value, one.is_table), ("a", "int", "1", false));
        assert_eq!((&*other.name, other.is_table), ("d", true));
        assert_eq!(result(Ok(json!({"error": "E"}))), Err("E".into()));
        assert_eq!(result(Err("no kernel".into())), Err("no kernel".into()));
    }

    #[test]
    fn rows_of_a_table_have_their_count() {
        let heads = json!([["", "a"], ["", "int64"]]);
        let value =
            json!({"heads": heads, "rows": [["0", "1"]], "labels": 1, "count": 30, "note": ""});
        let (table, count) = read_rows(&value);
        assert_eq!((count, table.labels, table.heads.len()), (30, 1, 2));
        assert_eq!(table.rows, [["0", "1"]]);
    }

    #[test]
    fn an_expression_has_one_line_and_quotes_its_arguments() {
        let expression = table("a'\"\\\n", 0, 5, 6, 7);
        assert!(!expression.contains('\n'));
        assert!(expression.contains(r#"[\"a'\\\"\\\\\\n\",0,5,6,7]"#), "{expression}");
    }
}
