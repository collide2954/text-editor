//! The code that changes a value in place.

use std::collections::BTreeMap;

use ruff_python_ast::{Expr, ExprCall};

/// The kinds of changes of a value in place. One cell can have several of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// Whether this changes a value that is not a module.
    pub of_value: bool,
    /// Whether this changes the settings of a module.
    pub of_module: bool,
    /// Whether a second run makes another value, as in `a[0] += 1`.
    pub adds_up: bool,
}

/// The changed names.
pub type Changes = BTreeMap<String, Change>;

impl Change {
    /// An assignment to a part of the value.
    pub const PART: Self = Self { of_value: true, of_module: true, adds_up: false };
    /// A call of an unknown method whose result is lost.
    pub const CALL: Self = Self { of_value: true, of_module: false, adds_up: false };
    /// A call of a function that changes the settings of its module.
    const SETTING: Self = Self { of_value: false, of_module: true, adds_up: false };

    #[must_use]
    pub const fn adding(self, adds_up: bool) -> Self {
        Self { adds_up, ..self }
    }

    /// Returns the change by a method with a known name. In most libraries, `is_statement` separates
    /// a method that changes its value from one that returns a new value.
    pub fn of_call(call: &ExprCall, is_statement: bool) -> Option<Self> {
        let Expr::Attribute(method) = &*call.func else { return None };
        if !is_plain(&method.value) {
            return None;
        }
        // A module has containers, such as `plt.rcParams` and `sys.path`, but its functions with
        // such names return new values.
        let is_inside = !method.value.is_name_expr();
        let of_module = Self { of_module: is_inside, ..Self::CALL };
        Some(match method.attr.as_str() {
            "append" | "appendleft" | "extend" | "extendleft" | "pop" | "popitem" | "popleft" => {
                of_module.adding(true)
            }
            "backward" | "partial_fit" | "step" | "train" | "train_on_batch" => {
                Self::CALL.adding(true)
            }
            // A second `fit` starts again in most libraries.
            "fit" | "fit_predict" | "fit_transform" | "load_state_dict" | "load_weights" => {
                Self::CALL
            }
            "setdefault" => of_module,
            "insert" | "remove" if is_statement => of_module.adding(true),
            "add_trace" | "reverse" if is_statement => Self::CALL.adding(true),
            "clear" | "update" if is_statement => of_module,
            "add" | "compile" | "discard" | "update_layout" | "update_traces" | "update_xaxes"
            | "update_yaxes"
                if is_statement =>
            {
                Self::CALL
            }
            // The one of Polars has the name of a column, and returns a new table.
            "sort" if is_statement && call.arguments.args.is_empty() => Self::CALL,
            "manual_seed" | "rc" | "rcdefaults" | "reset_defaults" | "reset_option"
            | "reset_orig" | "seed" | "set" | "use" => Self::SETTING,
            name if name.starts_with("set_") => Self::SETTING,
            _ => return None,
        })
    }
}

/// Adds a change to the ones of the same name.
pub fn add(changes: &mut Changes, name: &str, change: Change) {
    let Change { of_value, of_module, adds_up } = change;
    let own = changes.entry(name.to_owned()).or_default();
    own.of_value |= of_value;
    own.of_module |= of_module;
    own.adds_up |= adds_up;
}

/// Whether an expression is a name or a part of its value, and not the result of a call.
fn is_plain(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::Attribute(attribute) => is_plain(&attribute.value),
        Expr::Subscript(subscript) => is_plain(&subscript.value),
        _ => false,
    }
}
