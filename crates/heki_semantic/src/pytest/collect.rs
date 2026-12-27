//! Reads the code an import of a module runs, one statement after the other, and lists what pytest
//! collects from the names it leaves.

use super::{PytestConventions, PytestFixture, PytestModule, PytestTestItem};
use crate::SemanticModel;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Decorator, Expr, ExprCall, Number, Operator, Stmt};
use heki_ast::{LineIndex, ParsedModule, Ranged};
use heki_env::is_stdlib_module;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;

/// The names the classes of a module may inherit, all together, and then the names and marks of what
/// it may list: each class of a chain has all tests of the ones above it.
const MOST_INHERITED: usize = 200_000;

/// The bytes of the names of a test that cost as much as one name.
const BYTES_PER_NAME: usize = 32;

/// The classes in classes a test may stand in: a name for a class of a class can lead on for ever.
const MOST_NESTED: usize = 20;

/// The marks one name may stand for: each use of the name takes them all over.
const MOST_MARKS: usize = 100;

/// The hooks that add tests, take some away, or mark them.
const COLLECTION_HOOKS: [&str; 7] = [
    "pytest_collect_file",
    "pytest_collection_modifyitems",
    "pytest_generate_tests",
    "pytest_itemcollected",
    "pytest_make_collect_report",
    "pytest_pycollect_makeitem",
    "pytest_pycollect_makemodule",
];

/// The fixtures pytest has itself, none with `params`.
const OWN_FIXTURES: [&str; 22] = [
    "cache",
    "capfd",
    "capfdbinary",
    "caplog",
    "capsys",
    "capsysbinary",
    "capteesys",
    "doctest_namespace",
    "monkeypatch",
    "pytestconfig",
    "pytester",
    "record_property",
    "record_testsuite_property",
    "record_xml_attribute",
    "recwarn",
    "request",
    "subtests",
    "testdir",
    "tmp_path",
    "tmp_path_factory",
    "tmpdir",
    "tmpdir_factory",
];

/// The functions of the standard library and of pytest that give back what they are given or look
/// up: any object.
const GIVE_ANYTHING: [&str; 13] = [
    "attrgetter",
    "copy",
    "deepcopy",
    "eval",
    "getattr",
    "methodcaller",
    "new_class",
    "next",
    "partial",
    "partialmethod",
    "reduce",
    "type",
    "vars",
];

/// The functions that give back a module.
const GIVE_MODULES: [&str; 3] = ["__import__", "import_module", "importorskip"];

/// What decorators of the standard library set on the function they are given.
const SET_BY_DECORATORS: [&str; 5] = [
    "__unittest_expecting_failure__",
    "__unittest_skip__",
    "__unittest_skip_why__",
    "__wrapped__",
    "patchings",
];

/// What a name or an expression stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    /// Of the standard library, a builtin, or of pytest: a module, or what one holds.
    Library,
    /// `unittest.TestCase`, or the one for coroutines.
    TestCase,
    /// `pytest.mark`.
    MarkFactory,
    /// `pytest.fixture`, or a function of another module of that name.
    FixtureMaker,
    Flag(bool),
    /// Neither a function nor a class, and without anything of another module in it.
    Plain,
    /// [`Self::Plain`], but it may hold what comes from another module.
    Holder,
    /// Marks of this module, by their place in [`Collector::marks`].
    Marks(usize),
    /// A function of this module that is no fixture, by its place in [`Collector::functions`].
    Function(usize),
    /// A class of this module, by its place in [`Collector::classes`].
    Class(usize),
    /// Another module of the project or of a dependency.
    Module,
    /// Anything: it comes from another module, or is computed.
    Unread,
}

impl Value {
    /// Whether it is, or holds, what another module may have made.
    fn is_foreign(self) -> bool {
        matches!(self, Self::Unread | Self::Module | Self::Holder)
    }
}

/// A name with the position of the statement that bound it.
#[derive(Debug, Clone, Copy)]
struct Bound {
    value: Value,
    at: u32,
}

type Names<'a> = FxHashMap<&'a str, Bound>;

/// What marks, one or several, do to a test.
#[derive(Debug, Clone)]
struct Marks<'a> {
    names: Vec<&'a str>,
    /// Those of `usefixtures`.
    fixtures: Vec<&'a str>,
    /// The arguments that `parametrize` gives itself.
    arguments: Vec<&'a str>,
    cases: usize,
    has_dynamic_cases: bool,
    /// The test may have an id in brackets.
    has_ids: bool,
    /// A `parametrize` among them may have no values.
    may_lack_cases: bool,
    /// There may be others.
    is_open: bool,
}

impl Default for Marks<'_> {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            fixtures: Vec::new(),
            arguments: Vec::new(),
            cases: 1,
            has_dynamic_cases: false,
            has_ids: false,
            may_lack_cases: false,
            is_open: false,
        }
    }
}

impl<'a> Marks<'a> {
    fn len(&self) -> usize {
        1 + self.names.len() + self.fixtures.len() + self.arguments.len()
    }

    fn add(&mut self, other: &Self) {
        self.names.extend(&other.names);
        self.fixtures.extend(&other.fixtures);
        self.arguments.extend(&other.arguments);
        self.cases = self.cases.saturating_mul(other.cases);
        self.has_dynamic_cases |= other.has_dynamic_cases;
        self.has_ids |= other.has_ids;
        self.may_lack_cases |= other.may_lack_cases;
        self.is_open |= other.is_open;
    }

    /// One of the two: what a name stands for after a condition.
    fn or(mut self, other: &Self) -> Self {
        self.names.retain(|name| other.names.contains(name));
        self.has_dynamic_cases |= other.has_dynamic_cases || self.cases != other.cases;
        self.has_ids |= other.has_ids;
        self.fixtures.extend(&other.fixtures);
        self.arguments.extend(&other.arguments);
        self.may_lack_cases |= other.may_lack_cases;
        self.is_open |= other.is_open;
        self
    }
}

struct Function<'a> {
    stmt: &'a Stmt,
    def: &'a ast::StmtFunctionDef,
    marks: Marks<'a>,
    /// How many arguments `mock.patch` gives it.
    patched: usize,
    is_static: bool,
}

struct Class<'a> {
    /// Its own and those it inherits.
    names: Names<'a>,
    marks: Marks<'a>,
    /// How many arguments `mock.patch` gives the methods in its own body.
    patched: usize,
    is_unittest: bool,
    /// It has a base of this module.
    is_derived: bool,
    /// One of these has a base of this module too.
    has_derived_base: bool,
    /// Tests or marks of it may come from another module, or its bases are not read in the order
    /// Python looks through them.
    is_open: bool,
}

/// What the classes around a test and the module give it.
struct Around<'a, 'm> {
    path: String,
    /// How many classes that are.
    depth: usize,
    marks: &'m Marks<'a>,
    patched: usize,
    class: Option<bool>,
}

struct Collector<'a> {
    model: &'a SemanticModel,
    module: &'a ParsedModule,
    lines: &'a LineIndex,
    conventions: &'a PytestConventions,
    /// The names of the module, then those of the class bodies around the statement.
    scopes: Vec<Names<'a>>,
    /// The names the module binds anywhere.
    bound: FxHashSet<&'a str>,
    /// The statement stands under a condition or in a loop.
    is_conditional: bool,
    marks: Vec<Marks<'a>>,
    functions: Vec<Function<'a>>,
    classes: Vec<Class<'a>>,
    /// The names of the fixtures that every test of the module can ask for.
    fixtures: FxHashSet<String>,
    keywords: BTreeSet<&'a str>,
    /// What is left of [`MOST_INHERITED`].
    left: usize,
    /// A listed test has a `parametrize` that may have no values.
    may_lack_cases: bool,
    out: PytestModule,
}

pub(super) fn collect<'a>(
    model: &'a SemanticModel,
    module: &'a ParsedModule,
    lines: &'a LineIndex,
    conventions: &'a PytestConventions,
) -> PytestModule {
    let bindings = model
        .scopes
        .first()
        .map_or(&[][..], |scope| &scope.bindings);
    let mut collector = Collector {
        model,
        module,
        lines,
        conventions,
        scopes: vec![Names::default()],
        bound: bindings.iter().map(|binding| &*binding.name).collect(),
        is_conditional: false,
        marks: Vec::new(),
        functions: Vec::new(),
        classes: Vec::new(),
        fixtures: FxHashSet::default(),
        keywords: BTreeSet::new(),
        left: MOST_INHERITED,
        may_lack_cases: false,
        out: PytestModule::default(),
    };
    collector.run(module.suite());
    collector.left = MOST_INHERITED;
    let names = collector.scopes.swap_remove(0);
    let mut everywhere = Everywhere::of(model, &names);
    everywhere.visit_body(module.suite());
    collector.list(&names);
    let Everywhere {
        mut marks,
        has_assertion,
        has_unread_marks,
        has_dynamic_collection,
        may_bind_tests,
        ..
    } = everywhere;
    if collector.may_lack_cases {
        // pytest gives one to the case it makes then, which one is a setting.
        marks.extend(["skip", "xfail"]);
    }
    let mut out = collector.out;
    out.all_marks = marks.into_iter().map(str::to_owned).collect();
    out.keywords = collector.keywords.into_iter().map(str::to_owned).collect();
    out.has_assertion = has_assertion;
    out.has_unread_marks |= has_unread_marks;
    out.has_dynamic_collection |= has_dynamic_collection;
    out.may_hold_unlisted_tests |= may_bind_tests;
    out
}

impl<'a> Collector<'a> {
    fn run(&mut self, suite: &'a [Stmt]) {
        for stmt in suite {
            let at = stmt.start().to_u32();
            if !self.model.in_type_checking(at) && !self.model.in_main_guard(at) {
                self.run_stmt(stmt, at);
            }
        }
    }

    /// Run a suite that a condition, an exception or a loop decides about.
    fn run_perhaps(&mut self, suite: &'a [Stmt]) {
        let around = std::mem::replace(&mut self.is_conditional, true);
        self.run(suite);
        self.is_conditional = around;
    }

    fn run_stmt(&mut self, stmt: &'a Stmt, at: u32) {
        match stmt {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.name.as_str();
                    let root = name.split('.').next().unwrap_or(name);
                    let bound = alias.asname.as_ref().map_or(root, |asname| asname.as_str());
                    let value = match is_library(root) {
                        true => Value::Library,
                        false => Value::Module,
                    };
                    self.bind(bound, value, at);
                }
            }
            Stmt::ImportFrom(import) => self.import_from(import, at),
            Stmt::FunctionDef(def) => {
                let value = self.define_function(stmt, def);
                self.bind(def.name.as_str(), value, at);
            }
            Stmt::ClassDef(class) => {
                let value = self.define_class(class);
                self.bind(class.name.as_str(), Value::Class(value), at);
            }
            Stmt::Assign(assign) => {
                let value = self.assigned(&assign.value);
                for target in &assign.targets {
                    self.assign(target, value, Some(&assign.value), at);
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Some(value) = &assign.value {
                    let assigned = self.assigned(value);
                    self.assign(&assign.target, assigned, Some(value), at);
                }
            }
            Stmt::AugAssign(assign) => {
                let added = self.assigned(&assign.value);
                let old = self.value_of(&assign.target);
                let value = match (old, added) {
                    (Value::Marks(old), Value::Marks(added)) => {
                        let mut marks = self.marks[old].clone();
                        marks.add(&self.marks[added]);
                        self.keep(marks)
                    }
                    _ if old.is_foreign() || added.is_foreign() => Value::Holder,
                    (Value::Marks(_), _) => old,
                    (_, Value::Marks(_)) => added,
                    _ => Value::Plain,
                };
                self.assign(&assign.target, value, None, at);
            }
            Stmt::Delete(delete) => {
                for target in &delete.targets {
                    if let (Expr::Name(name), false) = (target, self.is_conditional) {
                        self.here().remove(name.id.as_str());
                    }
                }
            }
            Stmt::Expr(expr) => self.run_call(&expr.value, at),
            Stmt::If(branch) => {
                self.run_perhaps(&branch.body);
                for clause in &branch.elif_else_clauses {
                    self.run_perhaps(&clause.body);
                }
            }
            Stmt::Try(attempt) => {
                self.run_perhaps(&attempt.body);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    self.run_perhaps(&handler.body);
                }
                self.run_perhaps(&attempt.orelse);
                self.run(&attempt.finalbody);
            }
            Stmt::With(with) => {
                for item in &with.items {
                    if let Some(target) = &item.optional_vars {
                        self.assign(target, Value::Unread, None, at);
                    }
                }
                self.run_perhaps(&with.body);
            }
            Stmt::For(each) => {
                self.out.has_dynamic_collection |= self.scopes.len() == 1;
                self.assign(&each.target, Value::Unread, None, at);
                self.run_perhaps(&each.body);
                self.run_perhaps(&each.orelse);
            }
            Stmt::While(each) => {
                self.out.has_dynamic_collection |= self.scopes.len() == 1;
                self.run_perhaps(&each.body);
                self.run_perhaps(&each.orelse);
            }
            Stmt::Match(cases) => {
                for case in &cases.cases {
                    self.run_perhaps(&case.body);
                }
            }
            _ => {}
        }
    }

    fn import_from(&mut self, import: &'a ast::StmtImportFrom, at: u32) {
        let module = import.module.as_ref().map_or("", |module| module.as_str());
        let is_library = import.level == 0 && is_library(module);
        for alias in &import.names {
            let name = alias.name.as_str();
            if name == "*" {
                // A hook may be among the names, as any test.
                self.out.has_dynamic_collection |= !is_library;
                if module == "unittest" {
                    self.bind("TestCase", Value::TestCase, at);
                    // `FunctionTestCase` is a test of its own.
                    self.out.may_hold_unlisted_tests = true;
                }
                continue;
            }
            let value = match is_library {
                true => member_of_library(name),
                false => Value::Unread,
            };
            let bound = alias.asname.as_ref().map_or(name, |asname| asname.as_str());
            self.bind(bound, value, at);
        }
    }

    /// A call for what it does: `cases.append(case)`, `register(TestA)`.
    fn run_call(&mut self, expr: &'a Expr, at: u32) {
        let Expr::Call(call) = expr else { return };
        let callee = self.value_of(&call.func);
        let given: Vec<Value> = arguments(call).map(|value| self.value_of(value)).collect();
        if let Expr::Attribute(method) = &*call.func
            && given.iter().any(|value| value.is_foreign())
        {
            self.fill(&method.value, at);
        }
        let is_test = |value: &Value| matches!(value, Value::Function(_) | Value::Class(_));
        if callee.is_foreign() && given.iter().any(is_test) {
            self.out.may_hold_unlisted_tests = true;
        }
    }

    /// Something of another module goes into what the name `holder` stands for.
    fn fill(&mut self, holder: &'a Expr, at: u32) {
        let Expr::Name(name) = holder else { return };
        match self.value_of(holder) {
            Value::Plain => self.bind(name.id.as_str(), Value::Holder, at),
            // It was empty, or has marks.
            Value::Marks(_) => self.bind(name.id.as_str(), Value::Unread, at),
            _ => {}
        }
    }

    fn here(&mut self) -> &mut Names<'a> {
        let last = self.scopes.len() - 1;
        &mut self.scopes[last]
    }

    fn bind(&mut self, name: &'a str, value: Value, at: u32) {
        if self.scopes.len() == 1 && name.starts_with("pytest_") && name != "pytest_plugins" {
            self.out.hooks.push(name.to_owned());
            self.out.has_dynamic_collection |= COLLECTION_HOOKS.contains(&name);
        }
        let old = self.here().get(name).map(|bound| bound.value);
        let value = match old {
            Some(old) if self.is_conditional => self.either(old, value),
            // The module or the class may go without this setting.
            None if self.is_conditional && ["__test__", "pytestmark"].contains(&name) => {
                self.either(Value::Plain, value)
            }
            _ => value,
        };
        self.here().insert(name, Bound { value, at });
    }

    /// What a name stands for that is one or the other.
    fn either(&mut self, old: Value, new: Value) -> Value {
        use Value::{Class, Flag, Function, Holder, Marks, Module, Plain, TestCase, Unread};
        match (old, new) {
            _ if old == new => new,
            (Unread | Module, _) | (_, Unread | Module) => Unread,
            (Function(old), Function(new_one)) => {
                // The last one is listed, and the first may have been another kind of test, with
                // other cases and fixtures.
                let marks = self.functions[old].marks.clone();
                let new = &mut self.functions[new_one].marks;
                new.has_dynamic_cases |= marks.has_dynamic_cases || marks.cases != new.cases;
                new.may_lack_cases |= marks.may_lack_cases;
                new.is_open |= marks.is_open;
                new.has_ids = true;
                Function(new_one)
            }
            (Class(_), Class(_)) => {
                self.out.may_hold_unlisted_tests = true;
                new
            }
            (Class(_) | Function(_), _) => old,
            (_, Class(_) | Function(_)) => new,
            (TestCase, _) | (_, TestCase) => TestCase,
            (Holder, _) | (_, Holder) => Holder,
            (Marks(old), Marks(new)) => {
                let marks = self.marks[old].clone().or(&self.marks[new]);
                self.keep(marks)
            }
            (Marks(marks), _) | (_, Marks(marks)) => {
                let marks = self.marks[marks].clone().or(&self::Marks::default());
                self.keep(marks)
            }
            (Flag(_), Flag(_)) => Unread,
            (Flag(_), _) | (_, Flag(_)) => Plain,
            _ => new,
        }
    }

    fn keep(&mut self, marks: Marks<'a>) -> Value {
        if marks.len() > MOST_MARKS {
            return Value::Unread;
        }
        self.marks.push(marks);
        Value::Marks(self.marks.len() - 1)
    }

    /// Take `n` of what is left to inherit and to list. Once it is spent, the module may hold more.
    fn spend(&mut self, n: usize) -> bool {
        let left = self.left.checked_sub(n);
        self.left = left.unwrap_or(0);
        self.out.may_hold_unlisted_tests |= left.is_none();
        left.is_some()
    }

    fn assigned(&mut self, expr: &'a Expr) -> Value {
        // `pytest.mark.slow(check)` is the function `check`, with the mark.
        if let Expr::Call(call) = expr
            && let ([marked], []) = (&*call.arguments.args, &*call.arguments.keywords)
            && matches!(self.value_of(marked), Value::Function(_) | Value::Class(_))
            && self.marks_of(&call.func).is_some()
        {
            return Value::Unread;
        }
        match self.marks_of(expr) {
            Some(marks) => self.keep(marks),
            None => self.value_of(expr),
        }
    }

    /// Bind `target`, `expr` being what `value` was read from.
    fn assign(&mut self, target: &'a Expr, value: Value, expr: Option<&'a Expr>, at: u32) {
        let (Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. })) =
            target
        else {
            return self.assign_one(target, value, at);
        };
        let has_star = |elts: &[Expr]| elts.iter().any(Expr::is_starred_expr);
        let given = expr.and_then(elements);
        match given.filter(|given| given.len() == elts.len() && !has_star(given)) {
            Some(given) if !has_star(elts) => {
                let values: Vec<Value> = given.iter().map(|expr| self.assigned(expr)).collect();
                for ((target, expr), value) in elts.iter().zip(given).zip(values) {
                    self.assign(target, value, Some(expr), at);
                }
            }
            _ => {
                let value = match value {
                    Value::Library | Value::Plain => Value::Plain,
                    _ => Value::Unread,
                };
                for target in elts {
                    self.assign(target, value, None, at);
                }
            }
        }
    }

    fn assign_one(&mut self, target: &'a Expr, value: Value, at: u32) {
        match target {
            Expr::Name(name) => self.bind(name.id.as_str(), value, at),
            Expr::Starred(rest) => {
                let value = match value.is_foreign() {
                    true => Value::Holder,
                    false => Value::Plain,
                };
                self.assign_one(&rest.value, value, at);
            }
            Expr::Attribute(member) => {
                let name = member.attr.as_str();
                match self.value_of(&member.value) {
                    Value::Class(_) => {
                        let is_test = self.may_name_tests(name);
                        let is_read = ["pytestmark", "__test__"].contains(&name);
                        self.out.may_hold_unlisted_tests |= is_test || is_read;
                    }
                    Value::Function(function) if name == "__test__" => {
                        let is_off = value == Value::Flag(false) && !self.is_conditional;
                        if let (Expr::Name(function), true) = (&*member.value, is_off) {
                            self.bind(function.id.as_str(), Value::Plain, at);
                        } else {
                            self.functions[function].marks.is_open = true;
                            self.out.may_hold_unlisted_tests = true;
                        }
                    }
                    Value::Function(function) => {
                        self.functions[function].marks.is_open |= name == "pytestmark";
                        self.keywords.insert(name);
                    }
                    _ => {}
                }
            }
            Expr::Subscript(item) if value.is_foreign() => self.fill(&item.value, at),
            _ => {}
        }
    }

    fn lookup(&self, name: &str) -> Value {
        let here = self.scopes.last().and_then(|names| names.get(name));
        let bound = here.or_else(|| self.scopes.first()?.get(name));
        match bound {
            Some(bound) => bound.value,
            // A builtin, unless it is bound in a way that is not read, or by a star import.
            None if self.bound.contains(name) || !self.model.star_imports.is_empty() => {
                Value::Unread
            }
            None => Value::Library,
        }
    }

    fn value_of(&self, expr: &Expr) -> Value {
        match expr {
            Expr::Name(name) => self.lookup(name.id.as_str()),
            Expr::BooleanLiteral(flag) => Value::Flag(flag.value),
            Expr::Attribute(member) => {
                let name = member.attr.as_str();
                match self.value_of(&member.value) {
                    Value::Library => member_of_library(name),
                    Value::Module | Value::Unread => match name {
                        "mark" => Value::MarkFactory,
                        "fixture" => Value::FixtureMaker,
                        _ => Value::Unread,
                    },
                    Value::Class(class) => (self.classes[class].names.get(name))
                        .map_or(Value::Unread, |bound| bound.value),
                    Value::Holder => Value::Holder,
                    _ => Value::Plain,
                }
            }
            Expr::Call(call) => self.result_of(call),
            // `Generic[T]`, `Base[int]`.
            Expr::Subscript(item) => match self.value_of(&item.value) {
                of @ (Value::Library | Value::TestCase | Value::Class(_)) => of,
                _ => Value::Unread,
            },
            Expr::List(_) | Expr::Tuple(_) | Expr::Set(_) => {
                let elements = elements(expr).unwrap_or_default();
                holder(elements.iter().any(|value| self.is_foreign_case(value)))
            }
            Expr::Dict(dict) => {
                let mut values = dict.items.iter().map(|item| &item.value);
                holder(values.any(|value| self.is_foreign_case(value)))
            }
            Expr::ListComp(ast::ExprListComp { elt, .. })
            | Expr::SetComp(ast::ExprSetComp { elt, .. })
            | Expr::Generator(ast::ExprGenerator { elt, .. }) => {
                // Its own variables are not read.
                holder(elt.is_name_expr() || self.is_foreign_case(elt))
            }
            Expr::Starred(rest) => self.value_of(&rest.value),
            Expr::Named(named) => self.value_of(&named.value),
            Expr::BinOp(sum) => {
                let sides = [&sum.left, &sum.right];
                holder(sides.iter().any(|side| self.value_of(side).is_foreign()))
            }
            Expr::If(choice) => self.one_of([&*choice.body, &*choice.orelse]),
            Expr::BoolOp(choice) => self.one_of(&choice.values),
            Expr::Lambda(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => Value::Unread,
            _ => Value::Plain,
        }
    }

    fn one_of<'e>(&self, choices: impl IntoIterator<Item = &'e Expr>) -> Value {
        let mut values = choices.into_iter().map(|choice| self.value_of(choice));
        let first = values.next().unwrap_or(Value::Plain);
        values.fold(first, |one, other| match (one, other) {
            _ if one == other => one,
            (Value::Plain | Value::Flag(_), Value::Plain | Value::Flag(_)) => Value::Plain,
            _ => Value::Unread,
        })
    }

    fn result_of(&self, call: &ExprCall) -> Value {
        let name = last_name(&call.func).unwrap_or_default();
        match self.value_of(&call.func) {
            Value::Library if GIVE_MODULES.contains(&name) => Value::Module,
            Value::Library if GIVE_ANYTHING.contains(&name) => Value::Unread,
            Value::Library if name == "param" => holder(self.has_foreign_marks(call)),
            of @ (Value::Library | Value::Class(_) | Value::Plain) => {
                let given: Vec<Value> = arguments(call).map(|arg| self.value_of(arg)).collect();
                // `staticmethod(check)`, `unittest.skip("later")(check)`.
                let is_function = |value: &Value| matches!(value, Value::Function(_));
                if !matches!(of, Value::Class(_)) && given.iter().any(is_function) {
                    return Value::Unread;
                }
                holder(given.iter().any(|value| value.is_foreign()))
            }
            Value::Holder => Value::Holder,
            Value::TestCase | Value::MarkFactory | Value::FixtureMaker => Value::Plain,
            _ => Value::Unread,
        }
    }

    /// Whether `value`, one of the values of a `parametrize`, may be a case with marks that another
    /// module made. A value inside another one is no case.
    fn is_foreign_case(&self, value: &Expr) -> bool {
        let found = self.value_of(value);
        let may_be_param = match value {
            Expr::Call(call) => last_name(&call.func) == Some("param"),
            // They stand for what is written elsewhere, or for one of several.
            Expr::Starred(_)
            | Expr::Name(_)
            | Expr::Attribute(_)
            | Expr::If(_)
            | Expr::BoolOp(_)
            | Expr::Named(_) => true,
            _ => false,
        };
        matches!(found, Value::Unread | Value::Module) || may_be_param && found.is_foreign()
    }

    /// Whether the call `param(...)` may give its case marks that another module made.
    fn has_foreign_marks(&self, param: &ExprCall) -> bool {
        let is_known = |marks: &Expr| self.marks_of(marks).is_some_and(|m| !m.is_open);
        (param.arguments.keywords.iter()).any(|keyword| match keyword.arg.as_deref() {
            Some("marks") => !is_known(&keyword.value),
            Some(_) => false,
            None => true,
        })
    }

    /// The marks `expr` stands for: a mark, a name of some, or several of these. `None` for anything
    /// else.
    fn marks_of<'e>(&self, expr: &'e Expr) -> Option<Marks<'e>>
    where
        'a: 'e,
    {
        match expr {
            Expr::Attribute(mark) if self.value_of(&mark.value) == Value::MarkFactory => {
                Some(Marks {
                    names: vec![mark.attr.as_str()],
                    ..Marks::default()
                })
            }
            Expr::Call(call) => {
                let mut marks = self.marks_of(&call.func)?;
                // Also of a name for `pytest.mark.parametrize`.
                let mark = marks.names.first().filter(|_| marks.names.len() == 1);
                match mark.copied() {
                    Some("usefixtures") => {
                        for fixture in arguments(call) {
                            match string(fixture) {
                                Some(name) => marks.fixtures.push(name),
                                // Asks for a fixture nobody knows.
                                None => marks.fixtures.push(""),
                            }
                        }
                    }
                    Some("parametrize") => self.read_cases(call, &mut marks),
                    _ => {}
                }
                Some(marks)
            }
            Expr::Name(name) => match self.lookup(name.id.as_str()) {
                Value::Marks(marks) => Some(self.marks[marks].clone()),
                _ => None,
            },
            Expr::List(_) | Expr::Tuple(_) | Expr::Set(_) => {
                let elements = elements(expr).unwrap_or_default();
                match elements {
                    [] => Some(Marks::default()),
                    _ => self.all_marks_of(elements.iter()),
                }
            }
            Expr::BinOp(sum) if sum.op == Operator::Add => {
                self.all_marks_of([&*sum.left, &*sum.right])
            }
            Expr::If(choice) => {
                let [one, other] = [&*choice.body, &*choice.orelse].map(|side| {
                    let marks = self.marks_of(side);
                    (side, marks)
                });
                if one.1.is_none() && other.1.is_none() {
                    return None;
                }
                let is_foreign = |(side, marks): &(&Expr, Option<Marks>)| {
                    marks.is_none() && self.value_of(side).is_foreign()
                };
                let is_open = is_foreign(&one) || is_foreign(&other);
                let mut either = one.1.unwrap_or_default().or(&other.1.unwrap_or_default());
                either.is_open |= is_open;
                Some(either)
            }
            _ => None,
        }
    }

    /// The marks of all of `parts`, `None` when none of them is a mark.
    fn all_marks_of<'e>(&self, parts: impl IntoIterator<Item = &'e Expr>) -> Option<Marks<'e>>
    where
        'a: 'e,
    {
        let mut all = Marks::default();
        let mut others = Vec::new();
        let mut has_marks = false;
        for part in parts {
            match self.marks_of(part) {
                Some(marks) => {
                    all.add(&marks);
                    has_marks = true;
                }
                None => others.push(part),
            }
        }
        has_marks.then(|| {
            all.is_open |= others.iter().any(|other| self.value_of(other).is_foreign());
            all
        })
    }

    /// Add what the call `parametrize(argnames, argvalues, ...)` does to `marks`.
    fn read_cases<'e>(&self, call: &'e ExprCall, marks: &mut Marks<'e>)
    where
        'a: 'e,
    {
        let argument = |name: &str, at: usize| call.arguments.find_argument_value(name, at);
        let names: Vec<&str> = match argument("argnames", 0) {
            Some(Expr::StringLiteral(names)) => {
                (names.value.to_str().split(',').map(str::trim)).collect()
            }
            Some(names) => elements(names)
                .into_iter()
                .flatten()
                .filter_map(string)
                .collect(),
            None => Vec::new(),
        };
        // The value of an indirect argument goes to the fixture of its name.
        let is_indirect = |name: &str| match argument("indirect", 2) {
            None | Some(Expr::BooleanLiteral(ast::ExprBooleanLiteral { value: false, .. })) => {
                false
            }
            Some(some) => elements(some)
                .is_none_or(|some| some.iter().any(|one| string(one).is_none_or(|n| n == name))),
        };
        (marks.arguments).extend(names.into_iter().filter(|name| !is_indirect(name)));
        let ids = argument("ids", 3);
        let has_written_ids = ids.is_none_or(|ids| match elements(ids) {
            Some(ids) => (ids.iter()).all(|id| id.is_literal_expr()),
            None => ids.is_none_literal_expr(),
        });
        marks.has_dynamic_cases |= !has_written_ids;
        marks.add(&self.cases_of(argument("argvalues", 1)));
    }

    /// What `values`, those of a `parametrize` or the `params` of a fixture, do to a test.
    fn cases_of(&self, values: Option<&Expr>) -> Marks<'static> {
        let written = values.and_then(elements);
        Marks {
            // Without a value pytest makes one case, which it skips.
            cases: written.map_or(1, |values| values.len().max(1)),
            has_dynamic_cases: written.is_none_or(|v| v.iter().any(Expr::is_starred_expr)),
            has_ids: true,
            may_lack_cases: written.is_none_or(|v| v.iter().all(Expr::is_starred_expr)),
            is_open: values.is_none_or(|values| self.value_of(values).is_foreign()),
            ..Marks::default()
        }
    }

    /// How many arguments the decorators from `mock.patch` give a test.
    fn patches(&self, decorators: &[Decorator]) -> usize {
        let gives_argument = |decorator: &&Decorator| {
            let Expr::Call(call) = &decorator.expression else {
                return false;
            };
            // The place of `new`, with which the test gets no argument.
            let new = match &*call.func {
                Expr::Name(patch) if patch.id.as_str() == "patch" => 1,
                Expr::Attribute(patch) if patch.attr.as_str() == "patch" => 1,
                Expr::Attribute(object) if object.attr.as_str() == "object" => 2,
                _ => return false,
            };
            call.arguments.find_argument_value("new", new).is_none()
        };
        decorators.iter().filter(gives_argument).count()
    }

    fn define_function(&mut self, stmt: &'a Stmt, def: &'a ast::StmtFunctionDef) -> Value {
        let mut marks = Marks::default();
        let mut fixture = None;
        let mut is_property = false;
        let mut is_static = false;
        for decorator in &def.decorator_list {
            let expr = &decorator.expression;
            if let Some(some) = self.marks_of(expr) {
                marks.add(&some);
                continue;
            }
            let (maker, call) = match expr {
                Expr::Call(call) => (&*call.func, Some(call)),
                maker => (maker, None),
            };
            match self.value_of(maker) {
                Value::FixtureMaker => fixture = Some(call),
                Value::Library => {
                    let name = last_name(maker).unwrap_or_default();
                    is_property |= ["property", "cached_property"].contains(&name);
                    is_static |= name == "staticmethod";
                    self.keywords.extend(SET_BY_DECORATORS);
                }
                _ => marks.is_open = true,
            }
        }
        if !marks.names.is_empty() {
            self.keywords.insert("pytestmark");
        }
        let function = Function {
            stmt,
            def,
            marks,
            patched: self.patches(&def.decorator_list),
            is_static,
        };
        if let Some(call) = fixture {
            let fixture = self.fixture(&function, call);
            if fixture.has_params {
                // Before pytest 6 the arguments had places.
                let params = call.and_then(|call| call.arguments.find_argument_value("params", 1));
                let cases = self.cases_of(params);
                self.may_lack_cases |= cases.may_lack_cases;
                self.out.has_unread_marks |= cases.is_open;
            }
            // One in a class is for the tests of the class.
            if self.scopes.len() == 1 && !self.is_conditional {
                self.fixtures.insert(fixture.name.clone());
            }
            self.out.fixtures.push(fixture);
        }
        if fixture.is_some() || is_property {
            return Value::Plain;
        }
        self.functions.push(function);
        Value::Function(self.functions.len() - 1)
    }

    fn fixture(&self, function: &Function<'a>, call: Option<&ExprCall>) -> PytestFixture {
        // Before pytest 6 the arguments had places.
        let argument = |name: &str, at: usize| call?.arguments.find_argument_value(name, at);
        let def = function.def;
        let is_set = |value: Option<&Expr>| match value {
            None | Some(Expr::NoneLiteral(_)) => false,
            Some(Expr::BooleanLiteral(flag)) => flag.value,
            Some(_) => true,
        };
        // Options that are unpacked may be any.
        let is_unpacked = call.is_some_and(|call| {
            let arguments = &call.arguments;
            arguments.args.iter().any(Expr::is_starred_expr)
                || arguments
                    .keywords
                    .iter()
                    .any(|keyword| keyword.arg.is_none())
        });
        let mut ports = FixedPorts::default();
        ports.visit_body(&def.body);
        let (first_line, def_line) = self.lines_of(function);
        PytestFixture {
            name: (argument("name", 4).and_then(string))
                .unwrap_or(&def.name)
                .to_owned(),
            scope: (argument("scope", 0).and_then(string))
                .unwrap_or("function")
                .to_owned(),
            autouse: is_unpacked || is_set(argument("autouse", 2)),
            has_params: is_unpacked || is_set(argument("params", 1)),
            is_async: def.is_async,
            first_line,
            def_line,
            dependencies: (self
                .asks_for(function, 0, self.scopes.len() > 1)
                .into_iter())
            .map(str::to_owned)
            .collect(),
            fixed_ports: ports.found.into_iter().collect(),
        }
    }

    fn lines_of(&self, function: &Function<'a>) -> (u32, u32) {
        let first = self.lines.line(function.def.start().to_u32());
        let def = (self.module).definition_keyword_line(function.stmt, self.lines);
        (first, def.unwrap_or(first))
    }

    /// The arguments pytest fills in with fixtures: those without a default, but for the ones that
    /// are filled in before, `self` and the `patched` ones.
    fn asks_for(&self, function: &Function<'a>, patched: usize, in_class: bool) -> Vec<&'a str> {
        let parameters = &function.def.parameters;
        let filled = usize::from(in_class && !function.is_static) + patched + function.patched;
        let positional = (parameters.posonlyargs.iter()).chain(&parameters.args);
        (positional.skip(filled))
            .chain(&parameters.kwonlyargs)
            .filter(|parameter| parameter.default.is_none())
            .map(|parameter| parameter.parameter.name.as_str())
            .collect()
    }

    fn define_class(&mut self, class: &'a ast::StmtClassDef) -> usize {
        let mut made = Class {
            names: Names::default(),
            marks: Marks::default(),
            patched: self.patches(&class.decorator_list),
            is_unittest: false,
            is_derived: false,
            has_derived_base: false,
            is_open: false,
        };
        let given = class.arguments.as_deref();
        // The first base comes first in the method resolution order.
        for base in given.iter().flat_map(|given| given.args.iter().rev()) {
            match self.value_of(base) {
                Value::Class(base) => self.inherit(base, &mut made),
                Value::TestCase => made.is_unittest = true,
                Value::Library | Value::Plain | Value::Flag(_) => {}
                _ => {
                    made.is_open = true;
                    let name = last_name(base).unwrap_or_default();
                    made.is_unittest |= name.ends_with("TestCase");
                }
            }
        }
        for keyword in given.iter().flat_map(|given| &given.keywords) {
            let is_metaclass = keyword
                .arg
                .as_ref()
                .is_none_or(|name| name.as_str() == "metaclass");
            made.is_open |= is_metaclass && self.value_of(&keyword.value).is_foreign();
        }
        for decorator in &class.decorator_list {
            let expr = &decorator.expression;
            match self.marks_of(expr) {
                Some(marks) => made.marks.add(&marks),
                None => {
                    let maker = expr.as_call_expr().map_or(expr, |call| &*call.func);
                    made.is_open |= self.value_of(maker) != Value::Library;
                }
            }
        }
        let around = std::mem::replace(&mut self.is_conditional, false);
        self.scopes.push(Names::default());
        self.run(&class.body);
        let mut own = self.scopes.pop().unwrap_or_default();
        self.is_conditional = around;
        match own.remove("pytestmark").map(|bound| bound.value) {
            Some(Value::Marks(marks)) => made.marks.add(&self.marks[marks]),
            Some(Value::Plain) | None => {}
            Some(_) => made.is_open = true,
        }
        made.names.extend(own);
        self.classes.push(made);
        self.classes.len() - 1
    }

    fn inherit(&mut self, base: usize, class: &mut Class<'a>) {
        let from = &self.classes[base];
        class.is_unittest |= from.is_unittest;
        // Two bases that may share one: what comes from it is found after both of them.
        let may_share = class.is_derived && (class.has_derived_base || from.is_derived);
        class.has_derived_base |= from.is_derived;
        class.is_derived = true;
        class.is_open |= from.is_open || may_share;
        class.marks.has_dynamic_cases |= may_share;
        let size = from.names.len() + from.marks.len();
        if self.spend(size) {
            let from = &self.classes[base];
            class.names.extend(&from.names);
            class.marks.add(&from.marks);
        } else {
            class.is_open = true;
        }
    }

    fn names_tests(&self, name: &str) -> bool {
        self.conventions.matches_function(name) || self.conventions.matches_class(name)
    }

    /// Whether an object of this name is likely one that holds tests, when nothing else tells.
    fn may_name_tests(&self, name: &str) -> bool {
        self.names_tests(name) || name.to_ascii_lowercase().contains("test")
    }

    /// List what pytest collects from the names the module has after its import.
    fn list(&mut self, names: &Names<'a>) {
        let mut marks = Marks::default();
        match names.get("pytestmark").map(|bound| bound.value) {
            Some(Value::Marks(of_module)) => marks.add(&self.marks[of_module]),
            Some(Value::Plain) | None => {}
            Some(_) => marks.is_open = true,
        }
        let known: BTreeSet<&str> = marks.names.iter().copied().collect();
        self.out.module_marks = known.into_iter().map(str::to_owned).collect();
        if names.get("__test__").map(|bound| bound.value) == Some(Value::Flag(false)) {
            return;
        }
        let around = Around {
            path: String::new(),
            depth: 0,
            marks: &marks,
            patched: 0,
            class: None,
        };
        for (name, value) in in_order(names) {
            self.list_one(name, value, &around);
        }
        self.out.may_have_case_ids |= self.asks_for_params();
    }

    fn list_one(&mut self, name: &str, value: Value, around: &Around<'a, '_>) {
        match value {
            Value::Function(function) => {
                let is_test = match around.class {
                    Some(true) => name.starts_with("test"),
                    _ => self.conventions.matches_function(name),
                };
                if is_test {
                    self.list_function(name, function, around);
                }
            }
            // The loader of `unittest` leaves out the classes in a class.
            Value::Class(class) if around.class != Some(true) => {
                self.list_class(name, class, around);
            }
            Value::Unread | Value::Library => {
                self.out.may_hold_unlisted_tests |= match around.class {
                    Some(true) => name.starts_with("test"),
                    // A function of the standard library may have the name of a test.
                    _ if value == Value::Library => self.names_tests(name),
                    _ => self.may_name_tests(name),
                };
            }
            _ => {}
        }
    }

    fn list_class(&mut self, name: &str, class: usize, around: &Around<'a, '_>) {
        let Class {
            names,
            is_unittest,
            is_open,
            ..
        } = &self.classes[class];
        let (is_unittest, is_open) = (*is_unittest, *is_open);
        let flag = names.get("__test__").map(|bound| bound.value);
        let is_undecided = flag.is_some_and(|flag| !matches!(flag, Value::Flag(_)));
        let is_chosen =
            is_unittest || flag == Some(Value::Flag(true)) || self.conventions.matches_class(name);
        let has_init = ["__init__", "__new__"]
            .iter()
            .any(|init| names.contains_key(init));
        let size = names.len() + around.marks.len() + self.classes[class].marks.len();
        if around.depth == MOST_NESTED || !self.spend(size + size_of(around, name)) {
            self.out.may_hold_unlisted_tests = true;
            return;
        }
        let Class {
            names,
            marks,
            patched,
            ..
        } = &self.classes[class];
        let names = in_order(names);
        if !is_chosen {
            // It may derive from a `TestCase` of another module.
            let may_be_chosen = is_open || is_undecided;
            self.out.may_hold_unlisted_tests |= may_be_chosen
                && (self.may_name_tests(name)
                    || names
                        .iter()
                        .any(|(name, _)| name.starts_with("test") || *name == "runTest"));
            return;
        }
        if flag == Some(Value::Flag(false)) || has_init && !is_unittest {
            return;
        }
        let mut all = around.marks.clone();
        all.add(marks);
        let around = Around {
            path: format!("{}{name}::", around.path),
            depth: around.depth + 1,
            marks: &all,
            patched: *patched,
            class: Some(is_unittest),
        };
        self.out.may_hold_unlisted_tests |= is_open || is_undecided;
        let before = self.out.tests.len();
        for (name, value) in &names {
            self.list_one(name, *value, &around);
        }
        if is_unittest
            && self.out.tests.len() == before
            && let Some((name, Value::Function(run))) = names.iter().find(|(n, _)| *n == "runTest")
        {
            self.list_function(name, *run, &around);
        }
    }

    fn list_function(&mut self, name: &str, function: usize, around: &Around<'a, '_>) {
        let of_function = &self.functions[function];
        let parameters = of_function.def.parameters.len();
        let size = around.marks.len() + of_function.marks.len() + parameters;
        if !self.spend(size + size_of(around, name)) {
            return;
        }
        let function = &self.functions[function];
        let mut marks = around.marks.clone();
        marks.add(&function.marks);
        let is_unittest = around.class == Some(true);
        let mut fixtures = match is_unittest {
            true => Vec::new(),
            false => self.asks_for(function, around.patched, around.class.is_some()),
        };
        let mut known: FxHashSet<&str> = marks.arguments.iter().copied().collect();
        fixtures.extend(&marks.fixtures);
        fixtures.retain(|fixture| known.insert(fixture));
        let (first_line, def_line) = self.lines_of(function);
        let is_async = function.def.is_async;
        self.out.has_unread_marks |= marks.is_open;
        self.may_lack_cases |= marks.may_lack_cases;
        self.out.may_have_case_ids |= marks.has_ids;
        let bytes: usize = fixtures.iter().map(|fixture| fixture.len()).sum();
        if self.spend(bytes / BYTES_PER_NAME) {
            self.out.tests.push(PytestTestItem {
                node_path: format!("{}{name}", around.path),
                is_async,
                is_unittest,
                first_line,
                def_line,
                static_cases: marks.cases,
                has_dynamic_parametrize: marks.has_dynamic_cases || marks.is_open,
                fixtures: fixtures.into_iter().map(str::to_owned).collect(),
            });
        }
    }

    /// Whether a listed test asks, by other fixtures too, for one that has `params`, or for one that
    /// may be of another module, which may have some: the module has none of the name, or only in a
    /// class or under a condition, or its own asks for one of the same name.
    fn asks_for_params(&self) -> bool {
        let mut known: FxHashMap<&str, Vec<&PytestFixture>> = FxHashMap::default();
        for fixture in &self.out.fixtures {
            known.entry(&fixture.name).or_default().push(fixture);
        }
        let mut used: Vec<&PytestFixture> = (self.out.fixtures.iter())
            .filter(|fixture| fixture.autouse)
            .collect();
        let asked = self.out.tests.iter().flat_map(|test| &test.fixtures);
        let mut names: Vec<&str> = asked.map(String::as_str).collect();
        let mut seen = FxHashSet::default();
        loop {
            for fixture in used.drain(..) {
                if fixture.has_params || fixture.dependencies.contains(&fixture.name) {
                    return true;
                }
                names.extend(fixture.dependencies.iter().map(String::as_str));
            }
            let Some(name) = names.pop() else {
                return false;
            };
            if seen.insert(name) {
                if !self.fixtures.contains(name) && !OWN_FIXTURES.contains(&name) {
                    return true;
                }
                used.extend(known.get(name).into_iter().flatten());
            }
        }
    }
}

/// What the path of `name` in `around` costs.
fn size_of(around: &Around<'_, '_>, name: &str) -> usize {
    1 + (around.path.len() + name.len()) / BYTES_PER_NAME
}

/// The names with what they stand for, by the place of the statement that binds them.
fn in_order<'a>(names: &Names<'a>) -> Vec<(&'a str, Value)> {
    let mut found: Vec<(&str, Bound)> = names.iter().map(|(name, bound)| (*name, *bound)).collect();
    found.sort_unstable_by_key(|(name, bound)| (bound.at, *name));
    (found.into_iter())
        .map(|(name, bound)| (name, bound.value))
        .collect()
}

/// Whether what `module` holds is known: it is in the standard library, or pytest's.
fn is_library(module: &str) -> bool {
    is_stdlib_module(module) || module.split('.').next() == Some("pytest")
}

fn member_of_library(name: &str) -> Value {
    match name {
        "TestCase" | "IsolatedAsyncioTestCase" => Value::TestCase,
        "mark" => Value::MarkFactory,
        "fixture" => Value::FixtureMaker,
        _ => Value::Library,
    }
}

fn holder(holds_foreign: bool) -> Value {
    match holds_foreign {
        true => Value::Holder,
        false => Value::Plain,
    }
}

fn arguments(call: &ExprCall) -> impl Iterator<Item = &Expr> {
    let keywords = call.arguments.keywords.iter().map(|keyword| &keyword.value);
    call.arguments.args.iter().chain(keywords)
}

fn elements(expr: &Expr) -> Option<&[Expr]> {
    match expr {
        Expr::List(list) => Some(&list.elts),
        Expr::Tuple(tuple) => Some(&tuple.elts),
        Expr::Set(set) => Some(&set.elts),
        _ => None,
    }
}

fn string(expr: &Expr) -> Option<&str> {
    Some(expr.as_string_literal_expr()?.value.to_str())
}

/// `b` of `b` and of `a.b`.
fn last_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(member) => Some(member.attr.as_str()),
        _ => None,
    }
}

/// The ports a function writes out.
#[derive(Default)]
struct FixedPorts {
    found: BTreeSet<u16>,
}

impl FixedPorts {
    fn read(&mut self, port: &Expr) {
        if let Expr::NumberLiteral(number) = port
            && let Number::Int(port) = &number.value
            && let Some(port) = port.as_u16()
            && port != 0
        {
            self.found.insert(port);
        }
    }
}

impl<'a> Visitor<'a> for FixedPorts {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            if let Some(port) = call.arguments.find_keyword("port") {
                self.read(&port.value);
            }
            let takes_address = [
                "HTTPServer",
                "TCPServer",
                "ThreadingHTTPServer",
                "UDPServer",
                "bind",
                "create_server",
            ];
            if last_name(&call.func).is_some_and(|name| takes_address.contains(&name)) {
                for address in &call.arguments.args {
                    if let Some([_, port, ..]) = elements(address) {
                        self.read(port);
                    }
                }
            }
        }
        visitor::walk_expr(self, expr);
    }
}

/// What the text of the whole module tells, the bodies of its functions too.
struct Everywhere<'a, 'n> {
    model: &'a SemanticModel,
    names: &'n Names<'a>,
    /// The names of `pytest.mark`.
    factories: FxHashSet<&'a str>,
    in_function: bool,
    marks: BTreeSet<&'a str>,
    has_assertion: bool,
    has_unread_marks: bool,
    has_dynamic_collection: bool,
    /// Names are bound by their text.
    may_bind_tests: bool,
}

impl<'a, 'n> Everywhere<'a, 'n> {
    fn of(model: &'a SemanticModel, names: &'n Names<'a>) -> Self {
        let imported = (model.imports.iter())
            .filter(|import| import.is_from && import.imported_name == "mark")
            .map(|import| import.bound_name.as_str());
        Self {
            model,
            names,
            factories: imported.collect(),
            in_function: false,
            marks: BTreeSet::new(),
            has_assertion: false,
            has_unread_marks: false,
            has_dynamic_collection: false,
            may_bind_tests: false,
        }
    }

    fn is_factory(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(name) => self.factories.contains(name.id.as_str()),
            Expr::Attribute(member) => member.attr.as_str() == "mark",
            _ => false,
        }
    }

    fn read_call(&mut self, call: &'a ExprCall) {
        let Some(name) = last_name(&call.func) else {
            return;
        };
        self.has_assertion |= match &*call.func {
            Expr::Attribute(_) if name.starts_with("assert") || name.starts_with("fail") => true,
            _ => ["raises", "warns", "deprecated_call", "fail"].contains(&name),
        };
        self.has_dynamic_collection |= name == "add_marker" && call.func.is_attribute_expr();
        if let Some(hook) = call.arguments.find_keyword("specname") {
            let is_known =
                string(&hook.value).is_some_and(|hook| !COLLECTION_HOOKS.contains(&hook));
            self.has_dynamic_collection |= !is_known;
        }
        if !call.func.is_name_expr() {
            return;
        }
        self.may_bind_tests |= match name {
            "globals" => true,
            "exec" | "locals" | "vars" => !self.in_function,
            "setattr" => match call.arguments.args.first() {
                Some(Expr::Name(object)) if self.in_function => {
                    let bound = self.names.get(object.id.as_str());
                    bound.is_some_and(|bound| matches!(bound.value, Value::Class(_)))
                }
                // `sys.modules[__name__]`
                object => !self.in_function || object.is_some_and(Expr::is_subscript_expr),
            },
            _ => false,
        };
    }
}

impl<'a> Visitor<'a> for Everywhere<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.model.in_type_checking(stmt.start().to_u32()) {
            return;
        }
        match stmt {
            Stmt::Assert(_) => self.has_assertion = true,
            Stmt::FunctionDef(def) => {
                self.has_dynamic_collection |= COLLECTION_HOOKS.contains(&def.name.as_str());
                let around = std::mem::replace(&mut self.in_function, true);
                visitor::walk_stmt(self, stmt);
                self.in_function = around;
                return;
            }
            Stmt::Assign(assign) if self.is_factory(&assign.value) => {
                let names = assign.targets.iter().filter_map(Expr::as_name_expr);
                self.factories.extend(names.map(|name| name.id.as_str()));
                return;
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Attribute(mark) if self.is_factory(&mark.value) => {
                self.marks.insert(mark.attr.as_str());
                return;
            }
            Expr::Call(call) => self.read_call(call),
            _ => {}
        }
        // `getattr(pytest.mark, name)`
        self.has_unread_marks |= is_read(expr) && self.is_factory(expr);
        visitor::walk_expr(self, expr);
    }
}

/// Whether `expr` is a name or an attribute that is not written to.
fn is_read(expr: &Expr) -> bool {
    match expr {
        Expr::Name(name) => name.ctx.is_load(),
        Expr::Attribute(member) => member.ctx.is_load(),
        _ => false,
    }
}
