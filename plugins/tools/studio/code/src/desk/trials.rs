use crate::cells::{Book, CellId, Dependents, Parameter, expressions, parameter};
use crate::contents::Contents;

const NO_PARAMETER: &str = "The line does not set a parameter, such as minutes = 40";

/// A comparison of the results for several values of a parameter.
pub struct Trials {
    /// A number that is different for each comparison.
    pub number: u64,
    /// The cell that sets the parameter.
    pub cell: CellId,
    pub name: String,
    /// The values as Python expressions. The first one is the value in the text.
    pub values: Vec<String>,
    /// The cells that run for each value, in the order of the text.
    pub cells: Vec<CellId>,
    /// The cells whose results can be different.
    pub affected: Vec<CellId>,
    /// Whether the results for the value in the text are known.
    pub has_own: bool,
    code: String,
    parameter: Parameter,
}

/// The results of a comparison.
pub struct Comparison<'a> {
    pub name: &'a str,
    pub values: &'a [String],
    /// Whether some code of the comparison runs or waits for the kernel.
    pub runs: bool,
    /// The cells with an output, in the order of the text.
    pub cells: Vec<Compared<'a>>,
}

/// The results of a cell for each value.
pub struct Compared<'a> {
    pub cell: CellId,
    pub name: Option<&'a str>,
    /// The first line of the cell, counted from 0.
    pub line: usize,
    /// The results in the order of the values. A missing one has not run yet.
    pub results: Vec<Option<&'a Contents>>,
}

/// Finds the parameter that a line of the text sets, with its cell and its code.
fn find(book: &Book, line: usize) -> Result<(CellId, &str, Parameter), String> {
    let found = || {
        let id = book.at(line)?;
        let (_, cell) = book.cells().find(|(own, _)| *own == id)?;
        let parameter = parameter(&cell.code, line.checked_sub(cell.first)?)?;
        Some((id, &*cell.code, parameter))
    };
    found().ok_or_else(|| NO_PARAMETER.into())
}

/// Returns the name and the value of the parameter that a line of the text sets.
pub fn parameter_at(book: &Book, line: usize) -> Result<(String, String), String> {
    let (_, code, parameter) = find(book, line)?;
    Ok((parameter.name, code[parameter.value].to_owned()))
}

impl Trials {
    /// Prepares a comparison of the parameter in a line with other values, which are a list of Python
    /// expressions.
    pub fn new(book: &Book, line: usize, values: &str, number: u64) -> Result<Self, String> {
        let (cell, code, parameter) = find(book, line)?;
        let others =
            expressions(values).ok_or("The values are not a list of Python expressions")?;
        let mut values = vec![code[parameter.value.clone()].to_owned()];
        for value in others {
            if !values.contains(&value) {
                values.push(value);
            }
        }
        if values.len() == 1 {
            return Err("Enter another value than the one in the text".into());
        }
        let (name, code) = (parameter.name.clone(), code.to_owned());
        let (cells, affected, has_own) = (Vec::new(), Vec::new(), false);
        let trials = Self { number, cell, name, values, cells, affected, has_own, code, parameter };
        let Dependents { cells, affected } = book.dependents(cell, &trials.code_for(1));
        Ok(Self { cells, affected, ..trials })
    }

    /// Returns the code of the cell with one of the values.
    pub fn code_for(&self, value: usize) -> String {
        let mut code = self.code.clone();
        code.replace_range(self.parameter.value.clone(), &self.values[value]);
        code
    }
}
