use std::ops::Range;

use ruff_python_ast::{Expr, ExprName, Stmt, StmtAnnAssign, StmtAssign};
use ruff_text_size::Ranged;

use super::syntax::{expression, module};

/// An assignment such as `minutes = 40`, whose value can be replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    /// The bytes of the value in the code of the cell.
    pub value: Range<usize>,
}

/// Returns the parameter that a line of a cell sets. The first line has the index 0.
pub fn parameter(code: &str, line: usize) -> Option<Parameter> {
    let line_of = |byte: usize| code[..byte].matches('\n').count();
    let statement = module(code)?.body.into_iter().find(|statement| {
        let range = statement.range().to_std_range();
        (line_of(range.start)..=line_of(range.end)).contains(&line)
    });
    let (target, value) = match statement? {
        Stmt::Assign(StmtAssign { mut targets, value, .. }) if targets.len() == 1 => {
            (targets.remove(0), value)
        }
        Stmt::AnnAssign(StmtAnnAssign { target, value: Some(value), .. }) => (*target, value),
        _ => return None,
    };
    let Expr::Name(ExprName { id, .. }) = target else { return None };
    Some(Parameter { name: id.to_string(), value: value.range().to_std_range() })
}

/// Splits a list of expressions such as `40, (1, 2)`. Returns `None` if it is not valid Python.
pub fn expressions(list: &str) -> Option<Vec<String>> {
    let code = format!("[{list}]");
    let Expr::List(list) = expression(&code)? else { return None };
    let is_starred = list.elts.iter().any(Expr::is_starred_expr);
    let texts = list.elts.iter().map(|value| code[value.range().to_std_range()].to_owned());
    (!is_starred && !list.elts.is_empty()).then(|| texts.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_with_an_assignment_sets_a_parameter() {
        let code = "#| label: x\nimport a\nminutes = 40  # for all\nlist: int = [\n  1,\n]\nif a:\n  b = 1\nc = d = 2\ne.f = 1\n";
        let found = |line| {
            let Parameter { name, value } = parameter(code, line)?;
            Some((name, code[value].to_owned()))
        };
        let named = |name: &str, value: &str| Some((name.to_owned(), value.to_owned()));
        assert_eq!(found(2), named("minutes", "40"));
        for line in 3..=5 {
            assert_eq!(found(line), named("list", "[\n  1,\n]"));
        }
        for line in [0, 1, 6, 7, 8, 9, 20] {
            assert_eq!(found(line), None, "{line}");
        }
    }

    #[test]
    fn a_list_of_expressions_is_split() {
        let split = |list| expressions(list);
        let texts = |texts: &[&str]| Some(texts.iter().map(|text| (*text).to_owned()).collect());
        assert_eq!(split("40, 50"), texts(&["40", "50"]));
        assert_eq!(
            split(" (1, 2), \"a, b\", f(x, y=1),"),
            texts(&["(1, 2)", "\"a, b\"", "f(x, y=1)"])
        );
        for list in ["", "1 +", "*a", "1] + [2", "a = 1"] {
            assert_eq!(split(list), None, "{list}");
        }
    }
}
