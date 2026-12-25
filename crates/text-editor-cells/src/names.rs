use std::collections::{BTreeMap, BTreeSet};
use std::mem;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_pattern, walk_stmt};
use ruff_python_ast::{
    Alias, Comprehension, ExceptHandler, Expr, ExprContext, IpyEscapeKind, Mod, Parameters,
    Pattern, Stmt, StmtClassDef, StmtFunctionDef, StmtIf, StmtMatch, StmtTry,
};
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::{Ranged, TextRange};

/// The names of the values that a cell shares with other cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    /// The names that get a new value, or lose theirs.
    pub sets: BTreeSet<String>,
    /// The names whose value stays the same one but gets other contents, as in `a[0] = 1`.
    pub changes: BTreeSet<String>,
    /// The names whose value can come from another cell.
    pub uses: BTreeSet<String>,
    /// The names of `sets` that an import gives. A call of their functions does not change them.
    pub modules: BTreeSet<String>,
    /// What the functions and the classes of the cell do when something calls them.
    pub later: BTreeMap<String, Effect>,
    /// The cell imports names that only Python can tell.
    pub has_star: bool,
}

/// What a function does with the names outside of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    pub uses: BTreeSet<String>,
    pub changes: BTreeSet<String>,
}

impl Effect {
    fn add(&mut self, other: Self) {
        self.uses.extend(other.uses);
        self.changes.extend(other.changes);
    }
}

/// Finds the names in the code of a cell, also when the code is not complete.
///
/// A name can change in ways that no program sees in the text, such as `shuffle(a)`, or a second
/// name for the same value.
pub fn names(code: &str) -> Names {
    let mut walker = Walker::new(Scope::Cell);
    if let Some(rest) = after_magic(code, &mut walker) {
        walker.read(&rest);
    }
    let Walker { mut names, bound, deleted, .. } = walker;
    // The old value stays when a branch with a new one does not run.
    let is_unsure = |name: &&String| !bound.contains(*name) && !deleted.contains(*name);
    let unsure = names.sets.iter().filter(is_unsure);
    names.uses.extend(unsure.cloned().collect::<Vec<_>>());
    names
}

/// The code without a command for the whole cell, such as `%%time`, or nothing if the command takes
/// the cell as something other than Python.
fn after_magic(code: &str, walker: &mut Walker) -> Option<String> {
    let is_first = |line: &&str| !line.trim().is_empty() && !line.starts_with("#|");
    let Some(line) = code.lines().find(is_first).filter(|line| line.starts_with("%%")) else {
        return Some(code.to_owned());
    };
    let mut words = line[2..].split_whitespace();
    let magic = words.next();
    if magic == Some("capture") {
        words.filter(|word| !word.starts_with('-')).for_each(|name| walker.store(name));
    } else if !matches!(magic, Some("time" | "timeit" | "prun")) {
        return None;
    }
    Some(code.replacen(line, "", 1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Cell,
    Class,
    Function,
}

/// Goes through code in the order in which Python runs it.
struct Walker {
    scope: Scope,
    names: Names,
    /// The names that have a value from this scope, whatever the way through the code was.
    bound: BTreeSet<String>,
    deleted: BTreeSet<String>,
    /// The names of the comprehensions and small functions around.
    hidden: Vec<BTreeSet<String>>,
    /// The names of a function that belong to the scopes outside.
    outer: BTreeSet<String>,
    /// The last statement, whose value the cell shows.
    shown: Option<TextRange>,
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
        }
    }

    fn read(&mut self, code: &str) {
        let options = ParseOptions::from(Mode::Ipython);
        let Mod::Module(module) = parse_unchecked(code, options).into_syntax() else { return };
        let is_shown = |last: &&Stmt| {
            let rest = code.get(last.end().to_usize()..).unwrap_or_default();
            !rest.trim_start().starts_with(';')
        };
        let shown = module.body.last().filter(is_shown).map(Ranged::range);
        let around = mem::replace(&mut self.shown, shown);
        self.visit_body(&module.body);
        self.shown = around;
    }

    fn load(&mut self, name: &str) {
        if self.hidden.iter().any(|names| names.contains(name)) {
            return;
        }
        if !self.bound.contains(name) {
            self.names.uses.insert(name.to_owned());
        }
        // The function is away during its own names, so that one that calls itself comes to an end.
        if let Some(effect) = self.names.later.remove(name) {
            let hidden = mem::take(&mut self.hidden);
            self.apply(&effect);
            self.hidden = hidden;
            self.names.later.insert(name.to_owned(), effect);
        }
    }

    fn apply(&mut self, effect: &Effect) {
        effect.uses.iter().for_each(|name| self.load(name));
        for name in effect.changes.iter().filter(|name| !self.bound.contains(*name)) {
            self.names.changes.insert(name.clone());
        }
    }

    fn store(&mut self, name: &str) {
        self.names.sets.insert(name.to_owned());
        self.names.modules.remove(name);
        self.names.later.remove(name);
        self.bound.insert(name.to_owned());
    }

    /// Notes that the value of a name gets other contents.
    fn change(&mut self, name: &str) {
        if self.hidden.iter().any(|names| names.contains(name)) {
            return;
        }
        self.load(name);
        if !self.bound.contains(name) {
            self.names.changes.insert(name.to_owned());
        }
    }

    fn change_root(&mut self, expr: &Expr) {
        if let Some(name) = root(expr) {
            self.change(name);
        }
    }

    fn delete(&mut self, name: &str) {
        self.load(name);
        self.bound.remove(name);
        self.names.later.remove(name);
        // The name is also gone when it was there before this cell.
        self.names.sets.insert(name.to_owned());
        self.deleted.insert(name.to_owned());
    }

    /// Goes through code that does not always run, and returns the names that have a value after it.
    /// There are none when the code never comes to its end.
    fn branch(&mut self, before: &BTreeSet<String>, body: &[Stmt]) -> Option<BTreeSet<String>> {
        self.bound.clone_from(before);
        self.visit_body(body);
        let leaves = matches!(
            body.last(),
            Some(Stmt::Raise(_) | Stmt::Return(_) | Stmt::Continue(_) | Stmt::Break(_))
        );
        (!leaves).then(|| self.bound.clone())
    }

    /// Goes on after some branches with the names that have a value after each of them.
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

    /// Notes what a function inside another one does. The outer one takes its own names out at its
    /// end, because they belong to it from its first line on.
    fn note(&mut self, effect: Effect) {
        self.names.uses.extend(effect.uses);
        self.names.changes.extend(effect.changes);
    }

    /// Goes through the parts of a comprehension, whose names nothing else sees.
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

    fn import(&mut self, alias: &Alias, is_from: bool) {
        let name = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
        if is_from && name == "*" {
            self.names.has_star = true;
            return;
        }
        // Without another name, `import a.b` gives the name `a`.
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
                if let Expr::Name(name) = &*assign.target {
                    self.load(&name.id);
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
                    self.change_root(&call.func);
                }
                self.visit_expr(&expression.value);
            }
            Stmt::IpyEscapeCommand(command) if command.kind == IpyEscapeKind::Magic => {
                if let Some(code) = command.value.strip_prefix("time ") {
                    self.read(code);
                }
            }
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
                if matches!(context, ExprContext::Store | ExprContext::Del) {
                    self.change_root(expr);
                }
                if let Expr::Call(call) = expr
                    && call.arguments.find_keyword("inplace").is_some_and(|keyword| {
                        matches!(&keyword.value, Expr::BooleanLiteral(is_on) if is_on.value)
                    })
                {
                    self.change_root(&call.func);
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

/// What a function does with the names outside of it when it runs.
fn inside(function: &StmtFunctionDef) -> Effect {
    let mut walker = Walker::new(Scope::Function);
    walker.visit_body(&function.body);
    let Walker { names, outer, .. } = walker;
    let mut own = own(&function.parameters);
    own.extend(names.sets.difference(&outer).cloned());
    let mut changes = &names.changes - &own;
    changes.extend(names.sets.intersection(&outer).cloned());
    Effect { uses: &names.uses - &own, changes }
}

fn own(parameters: &Parameters) -> BTreeSet<String> {
    parameters.iter().map(|parameter| parameter.name().to_string()).collect()
}

/// The names that the left side of an assignment gives.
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

/// The name at the start of a value, such as `a` in `a.b[0].c()`.
fn root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(&name.id),
        Expr::Attribute(attribute) => root(&attribute.value),
        Expr::Subscript(subscript) => root(&subscript.value),
        Expr::Call(call) if call.func.is_attribute_expr() => root(&call.func),
        _ => None,
    }
}
