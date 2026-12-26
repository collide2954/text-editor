use std::collections::{BTreeMap, BTreeSet};
use std::mem;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_pattern, walk_stmt};
use ruff_python_ast::{
    Alias, Comprehension, ExceptHandler, Expr, ExprContext, IpyEscapeKind, Parameters, Pattern,
    Stmt, StmtClassDef, StmtFunctionDef, StmtIf, StmtMatch, StmtTry,
};
use ruff_text_size::{Ranged, TextRange};

use super::change::{Change, Changes, add};
use super::magic::{First, Timed, expressions, split, stored};
use super::syntax::{expression, module};

/// The names of the values that a cell shares with other cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    /// The names that are assigned or deleted.
    pub sets: BTreeSet<String>,
    /// The names whose value is changed in place, as in `a[0] = 1`.
    pub changes: Changes,
    /// The names whose value can come from another cell.
    pub uses: BTreeSet<String>,
    /// The names of `sets` that are imported. A call of their functions does not change them.
    pub modules: BTreeSet<String>,
    /// The effect of a call of each function and class that the cell defines.
    pub later: BTreeMap<String, Effect>,
    /// Whether the cell has a wildcard import, whose names are unknown.
    pub has_star: bool,
}

/// The names of outer scopes that a function uses and changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub uses: BTreeSet<String>,
    pub changes: Changes,
}

impl Effect {
    fn add(&mut self, other: Self) {
        self.uses.extend(other.uses);
        other.changes.iter().for_each(|(name, change)| add(&mut self.changes, name, *change));
    }
}

/// Finds the names in the code of a cell, even if the code is incomplete.
///
/// Some changes cannot be found in the text, such as `shuffle(a)`, or a change through a second name
/// for the same value.
pub fn names(code: &str) -> Names {
    let mut walker = Walker::new(Scope::Cell);
    match First::magic(code) {
        Some(first) => walker.visit_magic(&first),
        None => walker.read(code),
    }
    let Walker { mut names, bound, deleted, .. } = walker;
    // A branch that assigns the name may not run, and then the name keeps its old value.
    let is_unsure = |name: &&String| !bound.contains(*name) && !deleted.contains(*name);
    let unsure = names.sets.iter().filter(is_unsure);
    names.uses.extend(unsure.cloned().collect::<Vec<_>>());
    names
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Cell,
    Class,
    Function,
}

/// Visits code in the order in which Python runs it.
struct Walker {
    scope: Scope,
    names: Names,
    /// The names that this scope has assigned in every branch.
    bound: BTreeSet<String>,
    deleted: BTreeSet<String>,
    /// The names of the surrounding comprehensions and lambda functions.
    hidden: Vec<BTreeSet<String>>,
    /// The names of a function that belong to an outer scope.
    outer: BTreeSet<String>,
    /// The last statement, whose value is the output of the cell.
    shown: Option<TextRange>,
    /// The expression that is the last visited statement.
    statement: Option<TextRange>,
    /// Whether the code is an argument of a magic, which cannot contain another one.
    is_in_magic: bool,
}

impl Walker {
    fn new(scope: Scope) -> Self {
        Self {
            scope,
            names: Names::default(),
            bound: BTreeSet::new(),
            deleted: BTreeSet::new(),
            hidden: Vec::new(),
            outer: BTreeSet::new(),
            shown: None,
            statement: None,
            is_in_magic: false,
        }
    }

    fn read(&mut self, code: &str) {
        let Some(module) = module(code) else { return };
        let is_shown = |last: &&Stmt| {
            let rest = code.get(last.end().to_usize()..).unwrap_or_default();
            !rest.trim_start().starts_with(';')
        };
        let shown = module.body.last().filter(is_shown).map(Ranged::range);
        let around = mem::replace(&mut self.shown, shown);
        self.visit_body(&module.body);
        self.shown = around;
    }

    /// Visits a cell with a magic such as `%%time`.
    fn visit_magic(&mut self, first: &First<'_>) {
        if let Some(timed) = Timed::new(first.name(), first.text()) {
            self.read_timed(&timed, first.rest);
        } else if first.is_python() {
            let words = first.text().split_whitespace();
            words.filter(|word| !word.starts_with('-')).for_each(|name| self.store(name));
            self.read(first.rest);
        } else {
            self.visit_text(first.text());
            stored(first.text()).for_each(|name| self.store(name));
        }
    }

    /// Visits a command in one line, such as `!ls {folder}`.
    fn visit_command(&mut self, kind: IpyEscapeKind, text: &str) {
        let (name, rest) = split(text);
        match kind {
            // The code of a magic cannot contain another one.
            IpyEscapeKind::Magic if self.is_in_magic => {}
            IpyEscapeKind::Magic => match Timed::new(name, rest) {
                Some(timed) => self.read_timed(&timed, ""),
                None => self.visit_text(rest),
            },
            IpyEscapeKind::Shell | IpyEscapeKind::ShCap => self.visit_text(text),
            _ => {}
        }
    }

    /// Visits the expressions that `IPython` replaces in the text of a command.
    fn visit_text(&mut self, text: &str) {
        for expression in expressions(text).iter().filter_map(|code| expression(code)) {
            self.visit_expr(&expression);
        }
    }

    /// Visits the code in the line of a magic, and then the code below it.
    fn read_timed(&mut self, timed: &Timed<'_>, below: &str) {
        let codes = [timed.code, below];
        if timed.is_apart {
            let mut inner = Self::new(Scope::Function);
            inner.is_in_magic = true;
            for code in codes {
                inner.read(code);
            }
            self.apply(&inner.effect(BTreeSet::new()));
        } else {
            self.is_in_magic = true;
            for code in codes {
                self.read(code);
            }
            self.is_in_magic = false;
        }
        timed.result.iter().for_each(|name| self.store(name));
    }

    fn load(&mut self, name: &str) {
        if self.hidden.iter().any(|names| names.contains(name)) {
            return;
        }
        if !self.bound.contains(name) {
            self.names.uses.insert(name.to_owned());
        }
        // The effect is removed during its own names, so that a recursive function terminates.
        if let Some(effect) = self.names.later.remove(name) {
            let hidden = mem::take(&mut self.hidden);
            self.apply(&effect);
            self.hidden = hidden;
            self.names.later.insert(name.to_owned(), effect);
        }
    }

    fn apply(&mut self, effect: &Effect) {
        effect.uses.iter().for_each(|name| self.load(name));
        for (name, change) in &effect.changes {
            if !self.bound.contains(name) {
                add(&mut self.names.changes, name, *change);
            }
        }
    }

    fn store(&mut self, name: &str) {
        self.names.sets.insert(name.to_owned());
        self.names.modules.remove(name);
        self.names.later.remove(name);
        self.bound.insert(name.to_owned());
    }

    /// Records that the value of a name is changed in place.
    fn change(&mut self, name: &str, change: Change) {
        if self.hidden.iter().any(|names| names.contains(name)) {
            return;
        }
        self.load(name);
        if !self.bound.contains(name) {
            add(&mut self.names.changes, name, change);
        }
    }

    fn change_root(&mut self, expr: &Expr, change: Change) {
        if let Some(name) = root(expr) {
            self.change(name, change);
        }
    }

    fn delete(&mut self, name: &str) {
        self.load(name);
        self.bound.remove(name);
        self.names.later.remove(name);
        // The name can also be from an earlier cell.
        self.names.sets.insert(name.to_owned());
        self.deleted.insert(name.to_owned());
    }

    /// Visits code that may not run, and returns the names that are assigned after it, or `None` if
    /// the code never reaches its end.
    fn branch(&mut self, before: &BTreeSet<String>, body: &[Stmt]) -> Option<BTreeSet<String>> {
        self.bound.clone_from(before);
        self.visit_body(body);
        let leaves = matches!(
            body.last(),
            Some(Stmt::Raise(_) | Stmt::Return(_) | Stmt::Continue(_) | Stmt::Break(_))
        );
        (!leaves).then(|| self.bound.clone())
    }

    /// Continues after some branches with the names that every branch assigns.
    fn join(
        &mut self,
        before: BTreeSet<String>,
        branches: impl IntoIterator<Item = Option<BTreeSet<String>>>,
    ) {
        let ends = branches.into_iter().flatten();
        self.bound = ends.reduce(|one, other| &one & &other).unwrap_or(before);
    }

    fn visit_if(&mut self, statement: &StmtIf) {
        self.visit_expr(&statement.test);
        let before = self.bound.clone();
        let mut ends = vec![self.branch(&before, &statement.body)];
        for clause in &statement.elif_else_clauses {
            self.bound.clone_from(&before);
            clause.test.iter().for_each(|test| self.visit_expr(test));
            ends.push(self.branch(&before, &clause.body));
        }
        if statement.elif_else_clauses.last().is_none_or(|clause| clause.test.is_some()) {
            ends.push(Some(before.clone()));
        }
        self.join(before, ends);
    }

    fn visit_match(&mut self, statement: &StmtMatch) {
        self.visit_expr(&statement.subject);
        let before = self.bound.clone();
        let mut ends = Vec::new();
        for case in &statement.cases {
            self.bound.clone_from(&before);
            self.visit_pattern(&case.pattern);
            case.guard.iter().for_each(|guard| self.visit_expr(guard));
            let start = self.bound.clone();
            ends.push(self.branch(&start, &case.body));
        }
        let takes_all =
            |pattern: &Pattern| matches!(pattern, Pattern::MatchAs(all) if all.pattern.is_none());
        let last = statement.cases.last();
        if !last.is_some_and(|case| case.guard.is_none() && takes_all(&case.pattern)) {
            ends.push(Some(before.clone()));
        }
        self.join(before, ends);
    }

    fn visit_try(&mut self, statement: &StmtTry) {
        let before = self.bound.clone();
        let mut end = self.branch(&before, &statement.body);
        if let Some(names) = end.take() {
            end = self.branch(&names, &statement.orelse);
        }
        let mut ends = vec![end];
        for ExceptHandler::ExceptHandler(handler) in &statement.handlers {
            self.bound.clone_from(&before);
            handler.type_.iter().for_each(|kind| self.visit_expr(kind));
            // Python deletes the name of the error after the handler.
            let own = handler.name.iter().map(ToString::to_string).collect();
            self.hidden.push(own);
            ends.push(self.branch(&before, &handler.body));
            self.hidden.pop();
        }
        self.join(before, ends);
        self.visit_body(&statement.finalbody);
    }

    fn visit_function(&mut self, function: &StmtFunctionDef) {
        function.decorator_list.iter().for_each(|decorator| self.visit_decorator(decorator));
        self.visit_parameters(&function.parameters);
        function.returns.iter().for_each(|kind| self.visit_annotation(kind));
        let effect = inside(function);
        if self.scope == Scope::Function {
            self.store(&function.name);
            self.note(effect);
            return;
        }
        // A decorator can call the function.
        if !function.decorator_list.is_empty() {
            self.apply(&effect);
        }
        self.store(&function.name);
        self.names.later.insert(function.name.to_string(), effect);
    }

    fn visit_class(&mut self, class: &StmtClassDef) {
        class.decorator_list.iter().for_each(|decorator| self.visit_decorator(decorator));
        class.arguments.iter().for_each(|arguments| self.visit_arguments(arguments));
        let mut body = Self::new(Scope::Class);
        body.visit_body(&class.body);
        let Names { uses, changes, later, .. } = body.names;
        let now = Effect { uses, changes };
        let mut effect = Effect::default();
        for method in later.into_values() {
            effect.add(method);
        }
        if self.scope == Scope::Function {
            self.store(&class.name);
            self.note(now);
            self.note(effect);
            return;
        }
        self.apply(&now);
        self.store(&class.name);
        self.names.later.insert(class.name.to_string(), effect);
    }

    /// Records the effect of a nested function. The outer function removes its own names at its end,
    /// because a local name is local from the first line.
    fn note(&mut self, effect: Effect) {
        self.names.uses.extend(effect.uses);
        effect
            .changes
            .iter()
            .for_each(|(name, change)| add(&mut self.names.changes, name, *change));
    }

    /// Visits a comprehension, whose names are local to it.
    fn visit_scope(&mut self, generators: &[Comprehension], values: &[&Expr]) {
        let Some((first, rest)) = generators.split_first() else { return };
        self.visit_expr(&first.iter);
        let mut own = BTreeSet::new();
        for generator in generators {
            targets(&generator.target, &mut own);
        }
        self.hidden.push(own);
        first.ifs.iter().for_each(|test| self.visit_expr(test));
        for generator in rest {
            self.visit_expr(&generator.iter);
            generator.ifs.iter().for_each(|test| self.visit_expr(test));
        }
        for value in values {
            self.visit_expr(value);
        }
        self.hidden.pop();
    }

    /// Returns the names of outer scopes that the code of a function uses and changes. `own` are the
    /// names of its parameters.
    fn effect(self, mut own: BTreeSet<String>) -> Effect {
        let Self { names, outer, .. } = self;
        own.extend(names.sets.difference(&outer).cloned());
        let mut changes = names.changes;
        changes.retain(|name, _| !own.contains(name));
        for name in names.sets.intersection(&outer) {
            let adds_up = names.uses.contains(name);
            add(&mut changes, name, Change::PART.adding(adds_up));
        }
        Effect { uses: &names.uses - &own, changes }
    }

    fn import(&mut self, alias: &Alias, is_from: bool) {
        let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
        if is_from && name == "*" {
            self.names.has_star = true;
            return;
        }
        // Without `as`, `import a.b` defines the name `a`.
        let name = if is_from { name } else { name.split('.').next().unwrap_or(name) };
        self.store(name);
        self.names.modules.insert(name.to_owned());
    }
}

impl<'a> Visitor<'a> for Walker {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::FunctionDef(function) => self.visit_function(function),
            Stmt::ClassDef(class) => self.visit_class(class),
            Stmt::If(statement) => self.visit_if(statement),
            Stmt::Match(statement) => self.visit_match(statement),
            Stmt::Try(statement) => self.visit_try(statement),
            Stmt::Import(import) => import.names.iter().for_each(|name| self.import(name, false)),
            Stmt::ImportFrom(import) => {
                import.names.iter().for_each(|name| self.import(name, true));
            }
            Stmt::Global(names) => {
                self.outer.extend(names.names.iter().map(ToString::to_string));
            }
            Stmt::Nonlocal(names) => {
                self.outer.extend(names.names.iter().map(ToString::to_string));
            }
            Stmt::AugAssign(assign) => {
                match &*assign.target {
                    Expr::Name(name) => self.load(&name.id),
                    target => self.change_root(target, Change::PART.adding(true)),
                }
                walk_stmt(self, statement);
            }
            Stmt::AnnAssign(assign) if assign.value.is_none() => {
                self.visit_annotation(&assign.annotation);
            }
            Stmt::Expr(expression) => {
                let value = match &*expression.value {
                    Expr::Await(wait) => &*wait.value,
                    value => value,
                };
                if let Expr::Call(call) = value
                    && call.func.is_attribute_expr()
                    && self.shown != Some(statement.range())
                {
                    self.change_root(&call.func, Change::CALL);
                }
                self.statement = Some(value.range());
                self.visit_expr(&expression.value);
            }
            Stmt::IpyEscapeCommand(command) => self.visit_command(command.kind, &command.value),
            _ => walk_stmt(self, statement),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) => match name.ctx {
                ExprContext::Load => self.load(&name.id),
                ExprContext::Store => self.store(&name.id),
                ExprContext::Del => self.delete(&name.id),
                ExprContext::Invalid => {}
            },
            Expr::Lambda(lambda) => {
                let parameters = lambda.parameters.as_deref();
                if let Some(parameters) = parameters {
                    self.visit_parameters(parameters);
                }
                self.hidden.push(parameters.map_or_default(own));
                self.visit_expr(&lambda.body);
                self.hidden.pop();
            }
            Expr::IpyEscapeCommand(command) => self.visit_command(command.kind, &command.value),
            Expr::ListComp(all) => self.visit_scope(&all.generators, &[&all.elt]),
            Expr::SetComp(all) => self.visit_scope(&all.generators, &[&all.elt]),
            Expr::Generator(all) => self.visit_scope(&all.generators, &[&all.elt]),
            Expr::DictComp(all) => {
                let key = all.key.as_deref();
                let values: Vec<_> = key.into_iter().chain([&*all.value]).collect();
                self.visit_scope(&all.generators, &values);
            }
            _ => {
                let context = match expr {
                    Expr::Attribute(attribute) => attribute.ctx,
                    Expr::Subscript(subscript) => subscript.ctx,
                    _ => ExprContext::Load,
                };
                match context {
                    ExprContext::Store => self.change_root(expr, Change::PART),
                    ExprContext::Del => self.change_root(expr, Change::PART.adding(true)),
                    _ => {}
                }
                if let Expr::Call(call) = expr {
                    let is_in_place = call.arguments.find_keyword("inplace").is_some_and(|keyword| {
                        matches!(&keyword.value, Expr::BooleanLiteral(is_on) if is_on.value)
                    });
                    if is_in_place {
                        self.change_root(&call.func, Change::CALL);
                    }
                    let is_statement = self.statement == Some(expr.range());
                    if let Some(change) = Change::of_call(call, is_statement) {
                        self.change_root(&call.func, change);
                    }
                }
                walk_expr(self, expr);
            }
        }
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        walk_pattern(self, pattern);
        let name = match pattern {
            Pattern::MatchAs(found) => found.name.as_ref(),
            Pattern::MatchStar(found) => found.name.as_ref(),
            Pattern::MatchMapping(found) => found.rest(),
            _ => None,
        };
        if let Some(name) = name {
            self.store(name);
        }
    }
}

/// Returns the names of outer scopes that a function uses and changes when it runs.
fn inside(function: &StmtFunctionDef) -> Effect {
    let mut walker = Walker::new(Scope::Function);
    walker.visit_body(&function.body);
    walker.effect(own(&function.parameters))
}

fn own(parameters: &Parameters) -> BTreeSet<String> {
    parameters.iter().map(|parameter| parameter.name().to_string()).collect()
}

/// Returns the names on the left side of an assignment.
fn targets(target: &Expr, names: &mut BTreeSet<String>) {
    match target {
        Expr::Name(name) => {
            names.insert(name.id.to_string());
        }
        Expr::Tuple(all) => all.elts.iter().for_each(|target| targets(target, names)),
        Expr::List(all) => all.elts.iter().for_each(|target| targets(target, names)),
        Expr::Starred(star) => targets(&star.value, names),
        _ => {}
    }
}

/// Returns the name at the start of an expression, such as `a` in `a.b[0].c()`.
fn root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(&name.id),
        Expr::Attribute(attribute) => root(&attribute.value),
        Expr::Subscript(subscript) => root(&subscript.value),
        Expr::Call(call) if call.func.is_attribute_expr() => root(&call.func),
        _ => None,
    }
}
