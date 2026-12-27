//! The fixture pytest binds to a parameter of a test or a fixture it calls: the parameter reads
//! as if annotated with what calling the fixture gives (assumption R9). The module facts come
//! from the declarations pass ([`PytestDecls`]). One lookup finds the fixtures pytest binds to a
//! name ([`Binding`]): the Advisory lane's parameter seeding reads their types
//! ([`TypeCtx::fixture_param`]), and `heki inspect` the fixture functions pytest calls for each
//! test and fixture ([`TypeCtx::fixture_requests`]).

use super::{
    KeyKind, ModuleDecls, ProjectDecls, TypeCtx, decorator_parts, module_prefix, split_top_level,
};
use crate::types::Ty;
use crate::{FuncKey, ModuleInput};
use heki_ast::Span;
use heki_env::pytest_plugins::{PLUGINS_GLOBAL as PLUGINS, plugin_names};
use heki_ir::small::{SmallMap, SmallSet};
use heki_ir::walk::{self, Budget, FnShape, Visit};
use heki_ir::{
    BuiltinKind, Change, ConstLiteral, FunctionKind, GlobalStores, InstKind, IrFunction, ParamInfo,
    VarId, grown_by_functions,
};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};

/// The key [`PytestDecls::parametrized`] holds for a parametrize mark whose names are no
/// literals: it may name any parameter.
const ANY_NAME: &str = "*";

/// The declared types of a generator fixture whose items are what it yields.
const ITERATORS: &[&str] = &[
    "typing.Generator",
    "typing.Iterator",
    "typing.Iterable",
    "collections.abc.Generator",
    "collections.abc.Iterator",
    "collections.abc.Iterable",
];

/// The hook that may parametrize any parameter of the tests it sees.
const GENERATE_TESTS: &str = "pytest_generate_tests";

/// The module or class attribute pytest reads the marks of its tests from.
const PYTESTMARK: &str = "pytestmark";

/// The attribute of a module, class, or function that tells pytest whether to collect it.
const TEST_FLAG: &str = "__test__";

/// pytest's builtin plugins every release heki models has, which an entry of `pytest_plugins`
/// names by their bare name: pytest imports `pytester` as `_pytest.pytester`, whatever module of
/// the project has that name.
const PYTEST_PLUGINS: &[&str] = &[
    "assertion",
    "cacheprovider",
    "capture",
    "debugging",
    "doctest",
    "faulthandler",
    "fixtures",
    "helpconfig",
    "junitxml",
    "legacypath",
    "logging",
    "main",
    "mark",
    "monkeypatch",
    "pastebin",
    "pytester",
    "pytester_assertions",
    "python",
    "recwarn",
    "reports",
    "runner",
    "setuponly",
    "setupplan",
    "skipping",
    "stepwise",
    "terminal",
    "threadexception",
    "tmpdir",
    "unittest",
    "unraisableexception",
    "warnings",
];

/// What pytest reads of one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestDecls {
    /// The fixtures at module level and in class bodies, by the name tests request them by, then
    /// by [`Fixture::key`] (after their class's qualname for one in a class body,
    /// `TestGroup.db`): the last definition in each scope, which the module or class holds.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub fixtures: SmallMap<String, SmallMap<String, Fixture>>,
    /// The functions defining module-level fixtures, by qualname, with the name of the first of
    /// their fixtures in [`Self::fixtures`].
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub functions: SmallMap<String, String>,
    /// The names the parametrize marks of the module's body and class bodies name outside the
    /// decorators of a function or class (`pytestmark`, a mark bound to a name), which may
    /// apply to any test of the module; [`ANY_NAME`] for argnames that are no literals.
    #[serde(default, skip_serializing_if = "SmallSet::is_empty")]
    pub parametrized: SmallSet<String>,
    /// The names the parametrize marks name that apply to the tests of one function or class
    /// only, by its qualname: those of its decorators, and for a class those of its body too.
    /// pytest keeps a class's marks on the class, so they apply to its subclasses' tests.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub marked: SmallMap<String, SmallSet<String>>,
    /// The project-relative POSIX directory of the module's file (`""` at the root): a
    /// `conftest.py` applies to the tests and fixtures below its directory, whatever name the
    /// layout gives its module. Every test file and `conftest.py` has these declarations.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// The module or one of its classes defines `pytest_generate_tests`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generates_tests: bool,
    /// Its `pytest_plugins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Plugins>,
    /// The calls of argnames and argvalues in the module's body and class bodies of a name it
    /// binds to an object of another module (`from helpers import p`, then `@p("db", [...])`),
    /// by that object's fqn, with the names the argnames give ([`ANY_NAME`] for no literals):
    /// parametrize marks when the project binds that object to `parametrize`
    /// ([`aliased_parametrize`]).
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub calls: SmallMap<String, SmallSet<String>>,
    /// The fixture names the `usefixtures` marks pytest applies to the tests of a function or
    /// class name, by its qualname ([`mark_place`]), `""` for the module's.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub uses: SmallMap<String, SmallSet<String>>,
    /// The names the parametrize marks pytest applies to the tests of a function or class give
    /// values themselves (not `indirect`), placed as [`Self::uses`]: pytest passes the tests
    /// the values, and calls no fixture of those names for them.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub direct: SmallMap<String, SmallSet<String>>,
    /// The module-level names the module body binds to one of pytest's marks
    /// (`requires_db = pytest.mark.usefixtures("db")`, `slow = pytest.mark.slow`), each with the
    /// fixture names it requests when it is a `usefixtures` mark: a decorator or `pytestmark`
    /// naming it applies the mark, in the module and in a module importing the name.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub named_marks: SmallMap<String, SmallSet<String>>,
    /// The names the module imports that a `pytestmark` (of the module, `""`, or of a class
    /// body, by its qualname) holds: a mark another module binds to the name applies its
    /// fixtures there ([`TypeCtx::imported_mark_uses`]).
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub imported_marks: SmallMap<String, SmallSet<String>>,
    /// The literal `__test__` the module (`""`), a class body (by the class's qualname), or the
    /// module body on a module-level function or class (`test_x.__test__ = False`, by its name)
    /// sets: pytest collects nothing of what holds a false one, and collects a class holding a
    /// true one whatever its name.
    #[serde(default, skip_serializing_if = "SmallMap::is_empty")]
    pub test_flags: SmallMap<String, bool>,
}

/// The plugins a module's `pytest_plugins` loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Plugins {
    /// The modules its string literals name.
    Named(Box<[String]>),
    /// A value heki cannot read: any plugin.
    Unknown,
}

/// A function decorated `@pytest.fixture`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fixture {
    /// The name tests request it by: `name=` of the decorator, else the function's.
    pub name: String,
    /// The function's qualname.
    pub function: String,
    /// The class whose body defines it, by qualname.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// `name=` gave its name: pytest registers it by that name, whatever name a module binds it
    /// to (also when it equals the function's).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renamed: bool,
    /// A generator fixture: the test receives what it yields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yields: bool,
    /// An `async def`: only a plugin heki does not read runs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_async: bool,
    /// `scope=` is anything but the literal `"function"`: one value serves several tests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_scope: bool,
    /// `autouse=True`: every test in its scope requests it by its name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autouse: bool,
}

impl Fixture {
    /// Its key in [`PytestDecls::fixtures`].
    fn key(&self) -> String {
        scope_key(self.owner.as_deref(), &self.name)
    }
}

/// The key of the fixture `name` at module level or in the body of the class `owner`.
fn scope_key(owner: Option<&str>, name: &str) -> String {
    match owner {
        Some(owner) => format!("{owner}.{name}"),
        None => name.to_owned(),
    }
}

impl PytestDecls {
    /// The module's facts, `None` when pytest reads nothing of it.
    pub(super) fn of(
        input: &ModuleInput<'_>,
        decls: &ModuleDecls,
        stores: &GlobalStores<'_>,
    ) -> Option<Self> {
        let mut out = Self {
            generates_tests: (decls.functions.keys())
                .any(|q| q == GENERATE_TESTS || q.ends_with(".pytest_generate_tests")),
            ..Self::default()
        };
        let decorated: Vec<(Span, &str)> = (input.ir.functions.iter())
            .flat_map(|f| (f.decorator_spans.iter()).map(|&span| (span, f.qualname.as_str())))
            .collect();
        out.named_marks = named_marks(input.ir.function(input.ir.module_fn), decls, stores);
        for f in &input.ir.functions {
            if f.is_module_body || f.is_class_body {
                out.read_body(f, decls, &decorated);
            } else if let Some(fixture) = fixture_of(f, decls) {
                (out.fixtures.entry(fixture.name.clone()).or_default())
                    .insert(fixture.key(), fixture);
            }
            // A decorator naming a mark the module binds to a name applies its fixtures (one
            // another module binds is read where a test is collected).
            let named = (f.decorators.iter())
                .filter_map(|d| out.named_marks.get(decorator_parts(d).0))
                .flatten()
                .cloned()
                .collect::<Vec<_>>();
            if !named.is_empty() {
                (out.uses.entry(f.qualname.clone()).or_default()).extend(named);
            }
        }
        // A module `__test__` bound again (also by a function declaring it `global`) may be
        // either value.
        if !stores.once(TEST_FLAG) {
            out.test_flags.remove("");
        }
        for (name, scopes) in &out.fixtures {
            if let Some(fixture) = scopes.get(name) {
                (out.functions.entry(fixture.function.clone())).or_insert_with(|| name.clone());
            }
        }
        out.plugins = plugins_of(input, decls, stores);
        let dir = input.rel_path.rsplit_once('/').map_or("", |(dir, _)| dir);
        out.dir = dir.to_owned();
        let empty = out.fixtures.is_empty()
            && out.parametrized.is_empty()
            && out.marked.is_empty()
            && out.calls.is_empty()
            && out.uses.is_empty()
            && out.named_marks.is_empty()
            && out.imported_marks.is_empty()
            && out.test_flags.is_empty()
            && !out.generates_tests
            && out.plugins.is_none();
        (scoped(decls) || !empty).then_some(out)
    }

    /// A parametrize mark of the module outside the decorators of a function or class may name
    /// `name`.
    fn parametrizes(&self, name: &str) -> bool {
        self.parametrized.contains(name) || self.parametrized.contains(ANY_NAME)
    }

    /// A parametrize mark applying to the tests of the function or class `qualname` only may
    /// name `name`.
    fn marks(&self, qualname: &str, name: &str) -> bool {
        (self.marked.get(qualname)).is_some_and(|n| n.contains(name) || n.contains(ANY_NAME))
    }

    /// Some parametrize mark of the module may name `name`.
    fn may_parametrize(&self, name: &str) -> bool {
        self.parametrizes(name) || (self.marked.keys()).any(|q| self.marks(q, name))
    }

    /// Record the names of a parametrize mark of `body` ([`place_mark`]), and those it gives
    /// values itself where pytest applies it ([`Self::direct`]): `at` is the function or class
    /// whose decorator holds it, and whether `pytestmark` holds it.
    fn add_mark(
        &mut self,
        body: &IrFunction,
        at: (Option<&str>, bool),
        (names, direct): (Vec<String>, Vec<String>),
    ) {
        if let Some(place) = mark_place(body, at) {
            (self.direct.entry(place).or_default()).extend(direct);
        }
        let places = (&mut self.marked, &mut self.parametrized);
        place_mark(places, body, at.0, names);
    }

    /// The fixture `name` the module (`owner` `None`) or the class `owner` defines.
    fn fixture(&self, owner: Option<&str>, name: &str) -> Option<&Fixture> {
        self.fixtures.get(name)?.get(&scope_key(owner, name))
    }

    /// The fixtures of the name `name` the module and its classes define.
    fn named(&self, name: &str) -> impl Iterator<Item = &Fixture> {
        self.fixtures
            .get(name)
            .into_iter()
            .flat_map(SmallMap::values)
    }

    /// The fixture the function `qualname` defines, at module level or in a class body.
    fn fixture_defined_by(&self, qualname: &str) -> Option<&Fixture> {
        (self.fixtures.values().flat_map(SmallMap::values)).find(|f| f.function == qualname)
    }

    /// The module-level fixture the function `qualname` defines.
    fn defined_by(&self, qualname: &str) -> Option<&Fixture> {
        self.fixture(None, self.functions.get(qualname)?)
    }

    /// The names its declarations mention.
    fn names(&self) -> impl Iterator<Item = &str> {
        (self.fixtures.keys().map(String::as_str))
            .chain(self.parametrized.iter().map(String::as_str))
            .chain(self.marked.values().flatten().map(String::as_str))
            .chain(self.generates_tests.then_some(GENERATE_TESTS))
            .chain(self.plugins.is_some().then_some(PLUGINS))
    }

    /// The parametrize calls of a module or class body. A call of a name the body or the module
    /// binds to `parametrize` (`params = pytest.mark.parametrize`) is one too, and a call of a
    /// name the module imports may be one ([`Self::calls`]).
    fn read_body(&mut self, body: &IrFunction, decls: &ModuleDecls, decorated: &[(Span, &str)]) {
        let defs: FxHashMap<VarId, &InstKind> = (body.blocks.iter())
            .flat_map(|b| &b.insts)
            .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
            .collect();
        let parametrize = |text: &str| text.rsplit('.').next() == Some("parametrize");
        let mut read_names = ReadNames::new(body);
        let pytestmark = OnceCell::new();
        // The function or class whose decorator holds the mark the call at `span` makes, and
        // whether `pytestmark` holds it.
        let held = |span: Span, dst: Option<VarId>| {
            let holder = mark_holder(decorated, span);
            let marks = || pytestmark.get_or_init(|| pytestmark_marks(body, &defs));
            (
                holder,
                holder.is_none() && dst.is_some_and(|d| marks().contains(&d)),
            )
        };
        for i in body.blocks.iter().flat_map(|b| &b.insts) {
            let (read, args, kwargs) = match &i.kind {
                InstKind::MethodCall {
                    method,
                    args,
                    kwargs,
                    ..
                } if method == "parametrize" => {
                    let at = held(i.span, i.kind.dst());
                    self.add_mark(body, at, parametrized_names(&defs, args, kwargs));
                    continue;
                }
                InstKind::MethodCall { method, args, .. } if method == "usefixtures" => {
                    let names = (args.iter()).filter_map(|&a| string_literal_var(&defs, a));
                    if let Some(place) = mark_place(body, held(i.span, i.kind.dst())) {
                        (self.uses.entry(place).or_default()).extend(names);
                    }
                    continue;
                }
                // `marks.params("db", [...])` of `import marks`.
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    ..
                } => {
                    let Some(recv) = read_names.dotted(*recv) else {
                        continue;
                    };
                    (format!("{recv}.{method}"), args, kwargs)
                }
                InstKind::Call {
                    callee,
                    callee_var,
                    args,
                    kwargs,
                    ..
                } => {
                    let named_parametrize = parametrize(callee)
                        || (decls.resolve_dotted(callee, false)).is_some_and(|s| parametrize(&s))
                        || callee_var.is_some_and(|v| read_names.reads_parametrize(v));
                    if named_parametrize {
                        let at = held(i.span, i.kind.dst());
                        self.add_mark(body, at, parametrized_names(&defs, args, kwargs));
                        continue;
                    }
                    // The name the callee reads, through the body's own names for it (`local =
                    // params` in a class body).
                    let read = callee_var.and_then(|v| read_names.dotted(v));
                    (read.unwrap_or_else(|| callee.clone()), args, kwargs)
                }
                _ => continue,
            };
            let resolved = decls.resolve_dotted(&read, false);
            if resolved.as_deref().is_some_and(parametrize) {
                let at = held(i.span, i.kind.dst());
                self.add_mark(body, at, parametrized_names(&defs, args, kwargs));
            } else if let Some(object) = resolved
                && imported(&read, decls)
                && !pytest_object(&object)
                && argument_count(args, kwargs) >= 2
            {
                let names = self.calls.entry(object).or_default();
                names.extend(argnames(&defs, args, kwargs));
            }
        }
        // `pytestmark` holding a `usefixtures` mark through a name (`pytestmark = requires_db`):
        // the body's own binding of the name, or a module-level one a class body reads.
        let marks = pytestmark.get_or_init(|| pytestmark_marks(body, &defs));
        let mut named = Vec::new();
        let mut imported = Vec::new();
        for &held in marks {
            let root = read_names.shape.copy_root(held);
            match defs.get(&root) {
                Some(InstKind::MethodCall { method, args, .. })
                    if root != held && method == "usefixtures" =>
                {
                    named.extend(args.iter().filter_map(|&a| string_literal_var(&defs, a)));
                }
                Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                    match self.named_marks.get(name) {
                        Some(uses) => named.extend(uses.iter().cloned()),
                        None => imported.extend(binding(decls, name).map(|_| name.clone())),
                    }
                }
                // The module body's own import of the name (`from marks import needs_db`).
                Some(InstKind::Import { .. }) => {
                    let name = body.var_name(root).filter(|n| binding(decls, n).is_some());
                    imported.extend(name.map(str::to_owned));
                }
                _ => {}
            }
        }
        let place = mark_place(body, (None, true));
        if let Some(place) = place.as_ref().filter(|_| !named.is_empty()) {
            (self.uses.entry(place.clone()).or_default()).extend(named);
        }
        if let Some(place) = place.filter(|_| !imported.is_empty()) {
            (self.imported_marks.entry(place).or_default()).extend(imported);
        }
        self.read_test_flags(body, &defs, &mut read_names);
    }

    /// The literal `__test__` values `body` sets ([`Self::test_flags`]): a class body's own, and
    /// for a module body its own and those it sets on its functions and classes.
    fn read_test_flags(
        &mut self,
        body: &IrFunction,
        defs: &FxHashMap<VarId, &InstKind>,
        read_names: &mut ReadNames<'_>,
    ) {
        let mut found: Vec<(String, VarId)> = Vec::new();
        for i in body.blocks.iter().flat_map(|b| &b.insts) {
            match &i.kind {
                InstKind::StoreGlobal { name, value } if name == TEST_FLAG => {
                    found.push((String::new(), *value));
                }
                InstKind::AttrStore { obj, attr, value } if attr == TEST_FLAG => {
                    found.push((read_names.dotted(*obj).unwrap_or_default(), *value));
                }
                kind if body.is_class_body => {
                    let named = kind.dst().filter(|&d| body.var_name(d) == Some(TEST_FLAG));
                    found.extend(named.map(|d| (body.qualname.clone(), d)));
                }
                _ => {}
            }
        }
        for (place, var) in found {
            match defs.get(&read_names.shape.copy_root(var)) {
                Some(InstKind::Const {
                    literal: ConstLiteral::Bool(set),
                    ..
                }) => self.test_flags.insert(place, *set),
                // A value heki cannot read: pytest's default holds as far as heki knows.
                _ => self.test_flags.remove(&place),
            };
        }
    }
}

/// Record the names of a mark of `body`: in `by_holder` for the function or class `holder`
/// whose decorator holds it, else in `outside` (it may apply to any test of the module), and in
/// `by_holder` for the class of a class body too.
fn place_mark(
    (by_holder, outside): (
        &mut SmallMap<String, SmallSet<String>>,
        &mut SmallSet<String>,
    ),
    body: &IrFunction,
    holder: Option<&str>,
    names: Vec<String>,
) {
    if let Some(qualname) = holder {
        (by_holder.entry(qualname.to_owned()).or_default()).extend(names);
        return;
    }
    if body.is_class_body {
        let class = by_holder.entry(body.qualname.clone()).or_default();
        class.extend(names.iter().cloned());
    }
    outside.extend(names);
}

/// The module-level names the module body `body` binds to one of pytest's marks, each with the
/// fixture names a `usefixtures` mark among them requests ([`PytestDecls::named_marks`]). A name
/// the module's code binds again or deletes (also in a function declaring it `global`), or binds
/// by an import, a `def`, or a `class`, is none, and so is a `parametrize` mark: the names it
/// gives values are read only from the decorator itself.
fn named_marks(
    body: &IrFunction,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> SmallMap<String, SmallSet<String>> {
    let defs: FxHashMap<VarId, &InstKind> = (body.blocks.iter())
        .flat_map(|b| &b.insts)
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    let mut read_names = ReadNames::new(body);
    let mut out: SmallMap<String, SmallSet<String>> = SmallMap::new();
    for i in body.blocks.iter().flat_map(|b| &b.insts) {
        let InstKind::StoreGlobal { name, value } = &i.kind else {
            continue;
        };
        let other = decls.imports.contains_key(name)
            || decls.functions.contains_key(name)
            || decls.classes.contains_key(name);
        if other || !stores.once(name) {
            continue;
        }
        let root = read_names.shape.copy_root(*value);
        let (read, uses) = match defs.get(&root) {
            Some(InstKind::MethodCall {
                recv, method, args, ..
            }) => {
                let Some(recv) = read_names.dotted(*recv) else {
                    continue;
                };
                let uses = (method == "usefixtures").then_some(args.as_slice());
                (format!("{recv}.{method}"), uses)
            }
            Some(InstKind::Call { callee, .. }) => (callee.clone(), None),
            Some(InstKind::AttrLoad { .. }) => match read_names.dotted(root) {
                Some(read) => (read, None),
                None => continue,
            },
            _ => continue,
        };
        let mark = decls.resolve_dotted(&read, false);
        if !mark.is_some_and(|s| is_mark_object(&s) && !s.ends_with(".parametrize")) {
            continue;
        }
        let names = (uses.into_iter().flatten()).filter_map(|&a| string_literal_var(&defs, a));
        out.entry(name.clone()).or_default().extend(names);
    }
    out
}

/// The function or class whose decorator holds the mark at `span`.
fn mark_holder<'d>(decorated: &[(Span, &'d str)], span: Span) -> Option<&'d str> {
    (decorated.iter())
        .find(|(at, _)| at.start <= span.start && span.end <= at.end)
        .map(|(_, qualname)| *qualname)
}

/// Where pytest applies a mark of `body` held `at` ([`PytestDecls::read_body`]): to the tests of
/// the function or class whose decorator holds it, or for a mark in `pytestmark`, of the class
/// of a class body or of the module (`""`). A mark bound to another name is not followed.
fn mark_place(body: &IrFunction, at: (Option<&str>, bool)) -> Option<String> {
    match at {
        (Some(holder), _) => Some(holder.to_owned()),
        (None, false) => None,
        (None, true) if body.is_class_body => Some(body.qualname.clone()),
        (None, true) => Some(String::new()),
    }
}

/// The marks `body` binds to `pytestmark`: the value it stores under the name, or each item of
/// the list or tuple display it stores there.
fn pytestmark_marks(body: &IrFunction, defs: &FxHashMap<VarId, &InstKind>) -> FxHashSet<VarId> {
    let insts = body.blocks.iter().flat_map(|b| &b.insts);
    let stored = insts.filter_map(|i| match &i.kind {
        InstKind::StoreGlobal { name, value } if name == PYTESTMARK => Some(*value),
        InstKind::Copy { dst, src } if body.var_name(*dst) == Some(PYTESTMARK) => Some(*src),
        _ => i
            .kind
            .dst()
            .filter(|&d| body.var_name(d) == Some(PYTESTMARK)),
    });
    let items = stored.flat_map(|value| match defs.get(&value) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Tuple,
            elems,
            ..
        }) => elems.clone(),
        _ => vec![value],
    });
    items.collect()
}

/// The names a parametrize call gives values ([`argnames`]), and those of them it gives values
/// itself: all but those it hands to their fixtures by `indirect`, none when heki cannot read
/// `indirect`.
fn parametrized_names(
    defs: &FxHashMap<VarId, &InstKind>,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
) -> (Vec<String>, Vec<String>) {
    let names = argnames(defs, args, kwargs);
    let indirect = indirect_names(defs, args, kwargs, &names).unwrap_or_else(|| names.clone());
    let direct: Vec<String> = (names.iter())
        .filter(|n| !indirect.contains(n))
        .cloned()
        .collect();
    (names, direct)
}

/// The names of `names` a parametrize call gives its fixtures (`indirect=True`, or a list or
/// tuple of names), none without `indirect`; `None` when heki cannot read the argument.
fn indirect_names(
    defs: &FxHashMap<VarId, &InstKind>,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
    names: &[String],
) -> Option<Vec<String>> {
    let indirect = (kwargs.iter())
        .find(|(k, _)| k.as_deref() == Some("indirect"))
        .map(|(_, v)| *v)
        .or_else(|| args.get(2).copied());
    let Some(indirect) = indirect else {
        return Some(Vec::new());
    };
    match defs.get(&indirect)? {
        InstKind::Const {
            literal: ConstLiteral::Bool(all),
            ..
        } => Some(if *all { names.to_vec() } else { Vec::new() }),
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Tuple,
            elems,
            ..
        } => (elems.iter())
            .map(|&e| string_literal_var(defs, e))
            .collect(),
        _ => None,
    }
}

/// The names `parametrize(argnames, ...)` gives values: a comma-separated string or a list or
/// tuple of strings, positional or `argnames=`; [`ANY_NAME`] for argnames that are no literals.
fn argnames(
    defs: &FxHashMap<VarId, &InstKind>,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
) -> Vec<String> {
    let argnames = (kwargs.iter())
        .find(|(k, _)| k.as_deref() == Some("argnames"))
        .map(|(_, v)| *v)
        .or_else(|| args.first().copied());
    match argnames.and_then(|v| strings(defs, v)) {
        Some(names) => (names.iter().flat_map(|n| n.split(',')))
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect(),
        None => vec![ANY_NAME.to_owned()],
    }
}

/// The dotted names the values of a body are read from (`params`, `marks.params`), through its
/// copies and attribute loads, to a global it loads or a name it binds (an import). Each value a
/// walk starts from or reaches keeps its answer, so the calls on one value walk its chain once.
struct ReadNames<'b> {
    shape: FnShape<'b>,
    known: FxHashMap<VarId, Option<String>>,
}

impl<'b> ReadNames<'b> {
    fn new(body: &'b IrFunction) -> Self {
        Self {
            shape: FnShape::new(body),
            known: FxHashMap::default(),
        }
    }

    /// `var` is a copy of an attribute `parametrize` (`params = pytest.mark.parametrize` in a
    /// class body).
    fn reads_parametrize(&self, var: VarId) -> bool {
        let root = self.shape.copy_root(var);
        let def = self.shape.inst(root).map(|i| &i.kind);
        matches!(def, Some(InstKind::AttrLoad { attr, .. }) if attr == "parametrize")
    }

    fn dotted(&mut self, var: VarId) -> Option<String> {
        let start = self.shape.copy_root(var);
        let mut attrs: Vec<&'b str> = Vec::new();
        let mut v = start;
        let base = loop {
            if let Some(known) = self.known.get(&v) {
                break known.clone();
            }
            match self.shape.inst(v).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    attrs.push(attr);
                    v = self.shape.copy_root(*obj);
                }
                Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }) => {
                    break Some(name.clone());
                }
                _ => break self.shape.f.var_name(v).map(str::to_owned),
            }
        };
        let name =
            base.map(|base| (attrs.iter().rev()).fold(base, |name, attr| format!("{name}.{attr}")));
        self.known.insert(start, name.clone());
        name
    }
}

/// The arguments of a call that may fill `parametrize`'s argnames and argvalues: the positional
/// ones and those two keywords.
fn argument_count(args: &[VarId], kwargs: &[(Option<String>, VarId)]) -> usize {
    let keywords = (kwargs.iter())
        .filter(|(k, _)| matches!(k.as_deref(), Some("argnames" | "argvalues")))
        .count();
    args.len() + keywords
}

/// An object of pytest itself, which heki reads by its name.
fn pytest_object(fqn: &str) -> bool {
    fqn.starts_with("pytest.") || fqn.starts_with("_pytest.")
}

/// The callee text `callee` reads a name the module binds to an object of another module: an
/// import, or an alias of one (`p = helpers.p`).
fn imported(callee: &str, decls: &ModuleDecls) -> bool {
    let first = callee.split('.').next().unwrap_or(callee);
    decls.imports.contains_key(first) || decls.aliases.contains_key(first)
}

/// The keys the project index lists `m` under for the parametrize marks its [`PytestDecls::calls`]
/// make, the callees whose object `object_of` names a `parametrize` ([`parametrized_key`]).
pub(super) fn aliased_parametrize<'m>(
    m: &'m ModuleDecls,
    object_of: impl Fn(&str) -> String + 'm,
) -> impl Iterator<Item = String> + 'm {
    (m.pytest.iter().flat_map(|d| &d.calls))
        .filter(move |(callee, _)| object_of(callee).rsplit('.').next() == Some("parametrize"))
        .flat_map(|(_, names)| names.iter().map(|name| parametrized_key(name)))
}

/// The key of the project index listing the modules whose calls of a name bound to another
/// module's `parametrize` name `name` ([`aliased_parametrize`]); the space keeps it apart from
/// every name a parameter has.
fn parametrized_key(name: &str) -> String {
    format!("parametrize {name}")
}

/// The modules pytest may load as plugins: each module a `pytest_plugins` names, `None` when one
/// is no literal (any module may be one).
pub(super) fn plugin_modules<'m>(
    modules: impl IntoIterator<Item = &'m ModuleDecls>,
) -> Option<FxHashSet<&'m str>> {
    let mut out = FxHashSet::default();
    for m in modules {
        match m.pytest.as_ref().and_then(|d| d.plugins.as_ref()) {
            Some(Plugins::Named(named)) => out.extend(named.iter().map(String::as_str)),
            Some(Plugins::Unknown) => return None,
            None => {}
        }
    }
    Some(out)
}

/// The names the project index lists `m` under ([`ProjectDecls::pytest_modules`]): those its
/// pytest declarations mention and, when pytest registers its fixtures (a test file, a
/// `conftest.py`, a plugin of `plugins`, any module when `None`), every name it binds to another
/// object ([`bindings`]): pytest registers a fixture by the name a module binds it to.
pub(super) fn indexed_names<'m>(
    m: &'m ModuleDecls,
    plugins: Option<&FxHashSet<&str>>,
) -> impl Iterator<Item = &'m str> {
    (m.pytest.iter().flat_map(|d| d.names())).chain(
        registers(m, plugins)
            .then(|| bindings(m).map(|(name, _)| name.as_str()))
            .into_iter()
            .flatten(),
    )
}

/// pytest registers the fixtures of `m`: a test file, a `conftest.py`, or a plugin of
/// `plugins` (any module when `None`).
fn registers(m: &ModuleDecls, plugins: Option<&FxHashSet<&str>>) -> bool {
    scoped(m) || plugins.is_none_or(|p| p.contains(m.module_name.as_str()))
}

/// The key of the project index listing the modules that register the fixture function `fqn`
/// of another module by a name they bind to it ([`ProjectDecls::fixture_binders`]).
fn binder_key(fqn: &str) -> String {
    format!("binds {fqn}")
}

/// The names a module binds at module level to another object by name, with that object's fqn:
/// its runtime imports and its aliases (`db = other`).
fn bindings(m: &ModuleDecls) -> impl Iterator<Item = (&String, &String)> {
    m.imports.iter().chain(&m.aliases)
}

/// The fqn of the object the module-level name `name` of `m` is bound to by name ([`bindings`]).
fn binding<'m>(m: &'m ModuleDecls, name: &str) -> Option<&'m String> {
    m.imports.get(name).or_else(|| m.aliases.get(name))
}

/// A test file pytest's default discovery collects (`test_*.py`, `*_test.py`).
fn collected_file(m: &ModuleDecls) -> bool {
    let stem = m.module_name.rsplit('.').next().unwrap_or(&m.module_name);
    !m.is_package && (stem.starts_with("test_") || stem.ends_with("_test"))
}

/// A test file or a `conftest.py`: pytest runs its hooks for the tests in it or below it only.
/// Any other module pytest reads is a plugin, whose hooks see every test.
fn scoped(m: &ModuleDecls) -> bool {
    collected_file(m) || is_conftest(m)
}

fn is_conftest(m: &ModuleDecls) -> bool {
    m.module_name.rsplit('.').next() == Some("conftest")
}

/// The key of the project index listing the `conftest.py` of the project-relative directory
/// of `m` when `m` is one ([`PytestDecls::dir`]); the space keeps it apart from every name a
/// parameter has.
pub(super) fn conftest_key(m: &ModuleDecls) -> Option<String> {
    let pytest = m.pytest.as_deref().filter(|_| is_conftest(m))?;
    Some(conftest_in(&pytest.dir))
}

fn conftest_in(dir: &str) -> String {
    format!("conftest in {dir}")
}

/// `dir` (project-relative POSIX, `""` at the root) and the directories above it, nearest
/// first, the root last.
fn directories_up(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(dir), |d| {
        (!d.is_empty()).then(|| d.rsplit_once('/').map_or("", |(up, _)| up))
    })
}

/// The classes `class` of `module` names, by qualname, innermost first: the class, then each
/// class its body is nested in (`TestOuter.TestInner`, then `TestOuter`).
fn enclosing_classes<'c>(module: &'c str, class: &'c str) -> impl Iterator<Item = String> + 'c {
    (std::iter::once(class.len()).chain(class.rmatch_indices('.').map(|(at, _)| at)))
        .map(move |end| format!("{module}.{}", &class[..end]))
}

/// The string literals `var` is: one, or the items of a list or tuple display of them.
fn strings(defs: &FxHashMap<VarId, &InstKind>, var: VarId) -> Option<Vec<String>> {
    match defs.get(&var)? {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Tuple,
            elems,
            ..
        } => elems.iter().map(|e| string_literal_var(defs, *e)).collect(),
        _ => string_literal_var(defs, var).map(|s| vec![s]),
    }
}

/// The text of the string literal `var` is.
fn string_literal_var(defs: &FxHashMap<VarId, &InstKind>, var: VarId) -> Option<String> {
    match defs.get(&var) {
        Some(InstKind::Const {
            literal: ConstLiteral::Str(s),
            ..
        }) => Some(s.clone()),
        _ => None,
    }
}

/// What the module's `pytest_plugins` names, `None` when the module binds no such name. pytest
/// reads the attribute once the module has run, so heki lists it only when every store of it is
/// in the module body and is a string (which pytest splits at commas) or a list or tuple display
/// of string literals, and no code of the module may grow a list stored there: the module body
/// uses it only to store it ([`only_stored`]: no comprehension's accumulator, `.append`, `+=`,
/// or second name of it), and no other function grows what it loads of the name
/// ([`grown_by_functions`]). A store in a function after `global`, or an import of the name, is
/// [`Plugins::Unknown`].
fn plugins_of(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    stores: &GlobalStores<'_>,
) -> Option<Plugins> {
    if decls.imports.contains_key(PLUGINS) {
        return Some(Plugins::Unknown);
    }
    if !stores.binds(PLUGINS) {
        return None;
    }
    let ir = input.ir;
    let body = ir.function(ir.module_fn);
    let insts = || body.blocks.iter().flat_map(|b| &b.insts);
    let defs: FxHashMap<VarId, &InstKind> = insts()
        .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
        .collect();
    let mut named = Vec::new();
    let mut lists = Vec::new();
    let mut count = 0;
    for i in insts() {
        let InstKind::StoreGlobal { name, value } = &i.kind else {
            continue;
        };
        if name != PLUGINS {
            continue;
        }
        count += 1;
        let listed: Option<Vec<String>> = match defs.get(value) {
            Some(InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            }) => Some(plugin_names(s).map(str::to_owned).collect()),
            Some(InstKind::AllocBuiltin {
                kind: kind @ (BuiltinKind::List | BuiltinKind::Tuple),
                elems,
                ..
            }) => {
                if *kind == BuiltinKind::List {
                    lists.push(*value);
                }
                (elems.iter().map(|e| string_literal_var(&defs, *e))).collect()
            }
            _ => None,
        };
        let Some(listed) = listed else {
            return Some(Plugins::Unknown);
        };
        named.extend(listed);
    }
    let grown = || {
        let names = FxHashSet::from_iter([PLUGINS]);
        !only_stored(body, &lists)
            || !grown_by_functions(
                &ir.functions,
                ir.module_fn,
                &ir.constants,
                &names,
                Change::Growth,
            )
            .is_empty()
    };
    if !stores.exactly(PLUGINS, count) || (!lists.is_empty() && grown()) {
        return Some(Plugins::Unknown);
    }
    Some(Plugins::Named(named.into()))
}

/// Whether the module body uses the list `displays` only to store them as `pytest_plugins` and
/// to name them (copies, and phis they enter), all in the same passes. The names are found in a
/// few passes over the body, each in block order; a body whose names still grow after them may
/// use them otherwise.
fn only_stored(body: &IrFunction, displays: &[VarId]) -> bool {
    const PASSES: usize = 4;
    let mut names: FxHashSet<VarId> = displays.iter().copied().collect();
    let mut settled = false;
    for _ in 0..PASSES {
        let before = names.len();
        for b in &body.blocks {
            for phi in &b.phis {
                if phi.incoming.iter().any(|(_, v)| names.contains(v)) {
                    names.insert(phi.dst);
                }
            }
            for i in &b.insts {
                if let InstKind::Copy { dst, src } = &i.kind
                    && names.contains(src)
                {
                    names.insert(*dst);
                }
            }
        }
        if names.len() == before {
            settled = true;
            break;
        }
    }
    settled
        && (body.blocks.iter().flat_map(|b| &b.insts)).all(|i| match &i.kind {
            InstKind::Copy { .. } => true,
            InstKind::StoreGlobal { name, .. } if name == PLUGINS => true,
            kind => !kind.operands().iter().any(|v| names.contains(v)),
        })
}

/// An entry of `pytest_plugins` naming a module of pytest itself: `_pytest.*`, or one of its
/// builtin plugins by its bare name ([`PYTEST_PLUGINS`]). It gives only pytest's own fixtures.
fn pytest_own(entry: &str) -> bool {
    entry.starts_with("_pytest.") || PYTEST_PLUGINS.contains(&entry)
}

/// The fixture `f` defines: a function at module level or in a class body decorated with
/// `pytest.fixture`, bare or called.
fn fixture_of(f: &IrFunction, decls: &ModuleDecls) -> Option<Fixture> {
    let placed = match &f.owner_class_qualname {
        Some(owner) => f.qualname == format!("{owner}.{}", f.name),
        None => f.qualname == f.name,
    };
    let decorator = (f.decorators.iter()).find(|d| is_fixture_decorator(d, decls))?;
    if !placed {
        return None;
    }
    let arguments = decorator
        .split_once('(')
        .map_or_else(Vec::new, |(_, args)| {
            let args = args.trim_end().strip_suffix(')').unwrap_or(args);
            split_top_level(args, ',')
                .into_iter()
                .filter_map(|arg| {
                    let (key, value) = match arg.trim().strip_prefix("**") {
                        Some(unpacked) => ("**", unpacked),
                        None => arg.split_once('=')?,
                    };
                    Some((key.trim().to_owned(), value.trim().to_owned()))
                })
                .collect()
        });
    let argument = |key: &str| (arguments.iter()).find_map(|(k, v)| (k == key).then_some(v));
    let renamed = argument("name").and_then(|value| string_literal(value));
    // An unpacked `**options` may give any scope.
    let shared_scope = argument("**").is_some()
        || argument("scope")
            .is_some_and(|value| string_literal(value).is_none_or(|scope| scope != "function"));
    let autouse = argument("autouse").is_some_and(|value| value == "True");
    Some(Fixture {
        name: renamed.clone().unwrap_or_else(|| f.name.clone()),
        function: f.qualname.clone(),
        owner: f.owner_class_qualname.clone(),
        renamed: renamed.is_some(),
        yields: matches!(
            f.kind,
            FunctionKind::Generator | FunctionKind::AsyncGenerator
        ),
        is_async: matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator),
        shared_scope,
        autouse,
    })
}

/// `pytest.fixture`, also called (`@pytest.fixture(scope="module")`).
fn is_fixture_decorator(text: &str, decls: &ModuleDecls) -> bool {
    decls
        .decorator_symbol(text)
        .is_some_and(|s| s == "pytest.fixture" || s == "_pytest.fixtures.fixture")
}

/// A decorator of pytest's marks (`pytest.mark.parametrize(...)`, `pytest.mark.slow`), which
/// leave the signature pytest reads as written.
fn is_mark(text: &str, decls: &ModuleDecls) -> bool {
    decls
        .decorator_symbol(text)
        .is_some_and(|s| is_mark_object(&s))
}

/// One of pytest's marks, by its fqn.
fn is_mark_object(fqn: &str) -> bool {
    fqn.starts_with("pytest.mark.") || fqn.starts_with("_pytest.mark.")
}

/// The text of a plain one-line string literal (`"db"`, `'db'`).
fn string_literal(text: &str) -> Option<String> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains(['\\', quote])).then(|| inner.to_owned())
}

/// Who requests a fixture by a parameter, and so where pytest's lookup starts.
#[derive(Clone, Copy)]
struct Requester<'f> {
    /// The test file of the test, the module of a fixture, or the place an overriding fixture
    /// was found at ([`FoundAt::Module`]).
    module: &'f str,
    /// The class of the test's node (a method's, or one a test file binds whose method it
    /// inherits), or of a fixture defined in a class body: its module and its qualname there.
    class: Option<(&'f str, &'f str)>,
    /// A fixture requesting the name it defines gets the one it overrides: the lookup starts
    /// past the fixture's own place.
    overriding: Option<&'f Fixture>,
}

/// How a test or a fixture requests a fixture ([`FixtureRequest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedBy {
    /// A parameter of that name.
    Parameter,
    /// A `usefixtures` mark of the test, its class, or its module.
    Usefixtures,
    /// An autouse fixture of that name in the test's scope.
    Autouse,
}

/// A fixture name a test or a fixture requests for the tests of a module, and the fixture
/// functions of the project pytest may call for it.
#[derive(Debug, Clone)]
pub struct FixtureRequest {
    pub requester: FuncKey,
    pub name: String,
    pub by: RequestedBy,
    pub fixtures: Vec<FuncKey>,
}

/// The classes of `unittest` whose subclasses pytest collects as unittest test cases.
const UNITTEST_CASES: &[&str] = &["unittest.case.TestCase", "unittest.TestCase"];

/// A test pytest collects from a test file ([`TypeCtx::collected_tests`]).
#[derive(Debug, Clone)]
pub struct CollectedTest {
    /// The test file, by module.
    pub module: String,
    /// The names of the test's node after the file: the classes, by the names the file and the
    /// class bodies around them bind them to, then the test's.
    pub names: Vec<String>,
    /// The function the test runs: the file's own, one it imports, or one its class inherits.
    pub function: FuncKey,
    /// The innermost class of the node: its module and its qualname there.
    pub class: Option<ClassPlace>,
    /// How the file binds the function, or the outermost class of the node.
    pub bound: TestBinding,
    kind: TestKind,
}

impl CollectedTest {
    /// Whether heki reads what the test requests: false for a method of a class with a base
    /// outside the project, which may hold fixtures and marks.
    pub fn requests_read(&self) -> bool {
        self.kind != TestKind::Unread
    }
}

/// How a test file binds the function or class pytest collects a test from
/// ([`CollectedTest::bound`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestBinding {
    /// The file defines it.
    Defined,
    /// The file imports it from the module, by name, that defines it.
    Import(String),
    /// A star import of the module, by name, binds it.
    StarImport(String),
}

/// How pytest passes fixtures to a test ([`CollectedTest`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestKind {
    /// A test function, or a method of a test class: its parameters request fixtures.
    Pytest,
    /// A method of a `unittest.TestCase`: no parameters, its marks and autouse fixtures only.
    Unittest,
    /// A method of a class with a base outside the project heki does not read, which may hold
    /// fixtures and marks: what it requests is not known.
    Unread,
}

/// A test pytest collects and the fixture functions pytest calls for it ([`FixtureCallers::tests`]).
#[derive(Debug, Clone)]
pub struct TestRun {
    pub test: CollectedTest,
    /// The `def` statement of the test's function, without its decorators.
    pub span: Span,
    /// The fixture functions pytest calls for the test, those it calls for them included, each
    /// once, in the order the lookups reach them.
    pub fixtures: Vec<CalledFixture>,
}

/// A fixture function pytest calls for a test ([`TestRun`]).
#[derive(Debug, Clone)]
pub struct CalledFixture {
    pub function: FuncKey,
    /// The name pytest registers it by.
    pub name: String,
    /// Its `def` statement without its decorators.
    pub span: Span,
}

impl TestRun {
    /// The run of `test`, whose function is `f`, with the fixtures of `closure` it `reached`.
    fn new<'f>(
        test: CollectedTest,
        f: &IrFunction,
        (closure, reached): (&TestClosure, &[usize]),
        function_of: &dyn Fn(&FuncKey) -> Option<&'f IrFunction>,
    ) -> Self {
        let mut seen = FxHashSet::default();
        let nodes = (reached.iter()).map(|&g| &closure.nodes[g]);
        let unique = nodes.filter(|(key, _, _)| seen.insert(key));
        let fixtures = unique
            .filter_map(|(key, fixture, _)| {
                function_of(key).map(|def| CalledFixture {
                    function: key.clone(),
                    name: fixture.name.clone(),
                    span: def.undecorated,
                })
            })
            .collect();
        Self {
            test,
            span: f.undecorated,
            fixtures,
        }
    }
}

/// What one test file gives ([`TypeCtx::fixture_requests`]): the fixture requests of its tests
/// and of the fixtures pytest calls for them, and its tests with those fixtures.
#[derive(Default)]
pub struct ModuleTests {
    pub requests: Vec<FixtureRequest>,
    pub tests: Vec<TestRun>,
}

/// A test or a fixture for which pytest calls a fixture function ([`FixtureCallers`]).
#[derive(Debug, Clone)]
pub struct FixtureCaller {
    pub requester: FuncKey,
    /// The requester's `def` statement without its decorators.
    pub span: Span,
    /// The fixture name it requests.
    pub name: String,
    pub by: RequestedBy,
    /// How many fixture functions pytest may call for the name there, over the tests it serves.
    pub candidates: usize,
}

/// The tests pytest collects from the test files of the project and the fixture functions it
/// calls for them ([`TypeCtx::fixture_requests`] of every module pytest reads), found on the
/// first ask: the tests and fixtures for which pytest calls each fixture function, and the tests.
pub struct FixtureCallers<'p> {
    decls: &'p ProjectDecls,
    kb: &'p EffectiveEcosystemKb,
    inputs: Vec<ModuleInput<'p>>,
    found: OnceCell<Collected>,
}

/// What [`FixtureCallers`] finds.
struct Collected {
    by_fixture: FxHashMap<FuncKey, Vec<FixtureCaller>>,
    tests: Vec<TestRun>,
}

impl<'p> FixtureCallers<'p> {
    /// The tests and callers among the modules of `inputs`.
    pub fn new(
        decls: &'p ProjectDecls,
        kb: &'p EffectiveEcosystemKb,
        inputs: impl IntoIterator<Item = ModuleInput<'p>>,
    ) -> Self {
        Self {
            decls,
            kb,
            inputs: inputs.into_iter().collect(),
            found: OnceCell::new(),
        }
    }

    /// The tests and fixtures for which pytest calls `fixture`, by requester.
    pub fn requesters_of(&self, fixture: &FuncKey) -> &[FixtureCaller] {
        let pytest = (self.decls.module(&fixture.module)).and_then(|m| m.pytest.as_deref());
        if !pytest.is_some_and(|p| p.fixture_defined_by(&fixture.qualname).is_some()) {
            return &[];
        }
        let by_fixture = &self.found.get_or_init(|| self.collect()).by_fixture;
        by_fixture.get(fixture).map_or(&[], Vec::as_slice)
    }

    /// Whether heki reads which functions and classes pytest collects: false when the project's
    /// pytest settings change it or load plugins, and then [`Self::tests`] is empty.
    pub fn collection_known(&self) -> bool {
        self.kb.pytest_discovery_known()
    }

    /// The tests pytest collects from the test files, each with the fixture functions it calls
    /// for it.
    pub fn tests(&self) -> &[TestRun] {
        &self.found.get_or_init(|| self.collect()).tests
    }

    fn collect(&self) -> Collected {
        let functions: FxHashMap<(&str, &str), &IrFunction> = (self.inputs.iter())
            .flat_map(|input| {
                let module = input.module_name.as_str();
                (input.ir.functions.iter()).map(move |f| ((module, f.qualname.as_str()), f))
            })
            .collect();
        let function_of =
            |key: &FuncKey| (functions.get(&(key.module.as_str(), key.qualname.as_str()))).copied();
        let mut requests: SmallMap<(FuncKey, String), (RequestedBy, SmallSet<FuncKey>)> =
            SmallMap::new();
        let mut tests = Vec::new();
        let read = |input: &&ModuleInput<'_>| {
            (self.decls.module(&input.module_name)).is_some_and(|m| m.pytest.is_some())
        };
        for input in self.inputs.iter().filter(read) {
            let cx = TypeCtx::new(input, self.decls, self.kb);
            let found = cx.fixture_requests(&function_of);
            for request in found.requests {
                let key = (request.requester, request.name);
                let (_, fixtures) = requests.entry(key).or_insert((request.by, SmallSet::new()));
                fixtures.extend(request.fixtures);
            }
            tests.extend(found.tests);
        }
        let mut by_fixture: FxHashMap<FuncKey, Vec<FixtureCaller>> = FxHashMap::default();
        let spans = (requests.into_iter())
            .filter_map(|(key, found)| Some((function_of(&key.0)?.undecorated, key, found)));
        for (span, (requester, name), (by, fixtures)) in spans {
            for fixture in &fixtures {
                by_fixture
                    .entry(fixture.clone())
                    .or_default()
                    .push(FixtureCaller {
                        requester: requester.clone(),
                        span,
                        name: name.clone(),
                        by,
                        candidates: fixtures.len(),
                    });
            }
        }
        Collected { by_fixture, tests }
    }
}

/// The fixtures the collected tests of one module reach ([`TypeCtx::fixture_requests`]): each
/// fixture function once per place the lookups found it at, the lookups made, and the requests
/// found.
#[derive(Default)]
struct TestClosure {
    /// The fixture functions reached, with their declarations and where the lookup found them.
    nodes: Vec<(FuncKey, Fixture, FoundAt)>,
    index: FxHashMap<(FuncKey, FoundAt), usize>,
    /// What the lookup of a name finds from the class of a test (`None` at module level), or
    /// past the place of the overriding fixture of [`Self::nodes`].
    found: FxHashMap<(Option<ClassPlace>, String, Option<usize>), Vec<usize>>,
    /// By requester and name, how it requests the name, and the fixture functions found.
    edges: SmallMap<(FuncKey, String), (RequestedBy, SmallSet<FuncKey>)>,
}

impl TestClosure {
    /// The fixtures the lookup of `name` finds for a test of `requester`'s place, or past the
    /// place of the fixture `overriding` of [`Self::nodes`] when that fixture requests the name
    /// it defines.
    fn fixtures_for(
        &mut self,
        cx: &TypeCtx<'_>,
        requester: &Requester<'_>,
        name: &str,
        overriding: Option<usize>,
    ) -> Vec<usize> {
        let class = overriding.is_none().then(|| {
            (requester.class).map(|(module, class)| (module.to_owned(), class.to_owned()))
        });
        let key = (class.flatten(), name.to_owned(), overriding);
        if let Some(found) = self.found.get(&key) {
            return found.clone();
        }
        let found = match overriding {
            None => cx.fixture_lookup::<FixtureFunctions>(name, requester),
            // pytest gives an overriding fixture the one before it from where it found it: the
            // test's class node, or the module whose namespace registers it, which may bind it
            // from another module (a `conftest.py` importing it).
            Some(g) => {
                let (function, fixture, at) = &self.nodes[g];
                let place = match at {
                    FoundAt::Class(module, class) => Requester {
                        module: requester.module,
                        class: Some((module, class)),
                        overriding: Some(fixture),
                    },
                    FoundAt::Module(module) => Requester {
                        module,
                        class: None,
                        overriding: Some(fixture),
                    },
                    FoundAt::Plugin => Requester {
                        module: &function.module,
                        class: None,
                        overriding: Some(fixture),
                    },
                };
                cx.fixture_lookup::<FixtureFunctions>(name, &place)
            }
        };
        let keys = found.map_or_else(Vec::new, |found| found.0);
        let found: Vec<usize> = (keys.into_iter())
            .filter_map(|(key, at)| self.fixture_node(cx, key, at))
            .filter(|&g| Some(g) != overriding)
            .collect();
        self.found.insert(key, found.clone());
        found
    }

    /// The node of the fixture function `key` found `at`.
    fn fixture_node(&mut self, cx: &TypeCtx<'_>, key: FuncKey, at: FoundAt) -> Option<usize> {
        let place = (key, at);
        if let Some(&g) = self.index.get(&place) {
            return Some(g);
        }
        let (key, at) = place;
        let pytest = cx.project.module(&key.module)?.pytest.as_deref()?;
        let fixture = pytest.fixture_defined_by(&key.qualname)?.clone();
        self.index
            .insert((key.clone(), at.clone()), self.nodes.len());
        self.nodes.push((key, fixture, at));
        Some(self.nodes.len() - 1)
    }

    /// Record that `requester` requests `name` `by` and gets the fixtures `found`.
    fn record(&mut self, requester: &FuncKey, name: &str, by: RequestedBy, found: &[usize]) {
        if found.is_empty() {
            return;
        }
        let key = (requester.clone(), name.to_owned());
        let (_, fixtures) = self.edges.entry(key).or_insert((by, SmallSet::new()));
        fixtures.extend(found.iter().map(|&g| self.nodes[g].0.clone()));
    }
}

/// A class by its module and its qualname there.
pub type ClassPlace = (String, String);

/// The functions defining fixtures in a module, by module, each read the first time a class
/// collects a method of the module ([`TypeCtx::collected_tests`]).
type FixtureFunctionsByModule = FxHashMap<String, FxHashSet<String>>;

/// What the classes of a test's node give it ([`TypeCtx::class_marks`]).
#[derive(Default)]
struct ClassMarks {
    /// The names their `usefixtures` marks and autouse fixtures request.
    requests: Vec<(String, RequestedBy)>,
    /// The names their parametrize marks give values themselves ([`PytestDecls::direct`]).
    direct: SmallSet<String>,
}

/// pytest may pass a fixture to the parameter: it has no default and is no `*args` or
/// `**kwargs`.
fn fixture_bindable(p: &ParamInfo) -> bool {
    !(p.has_default || p.is_vararg || p.is_kwarg)
}

/// What the lookup of the fixture pytest binds to a name gives for the fixtures it finds: the
/// type the requester receives ([`TypeCtx::fixture_param`]), or the fixture functions pytest
/// calls ([`TypeCtx::fixture_requests`]).
pub(super) trait Binding: Clone {
    /// What the fixture `fixture` of `module` the lookup found `at` gives; `None` when heki
    /// cannot tell.
    fn of_fixture(cx: &TypeCtx<'_>, module: &str, fixture: &Fixture, at: FoundAt) -> Option<Self>;
    /// What pytest's own fixture `name` gives; `None` for none.
    fn builtin(cx: &TypeCtx<'_>, name: &str) -> Option<Self>;
    /// What either of two answers gives; `None` when heki cannot tell.
    fn either(self, other: &Self) -> Option<Self>;
    /// The answers per name of [`TypeCtx::plugin_fixtures`] the context keeps.
    fn kept_plugins<'c>(cx: &'c TypeCtx<'_>) -> Option<&'c Kept<Option<PluginFixtures<Self>>>>;
}

/// Answers a context keeps per fixture name.
pub(super) type Kept<T> = RefCell<FxHashMap<String, T>>;

impl Binding for Ty {
    fn of_fixture(cx: &TypeCtx<'_>, module: &str, fixture: &Fixture, _: FoundAt) -> Option<Self> {
        cx.fixture_ty(module, fixture)
    }

    fn builtin(cx: &TypeCtx<'_>, name: &str) -> Option<Self> {
        cx.kb.fixture_class(name).map(Ty::inst)
    }

    fn either(self, other: &Self) -> Option<Self> {
        self.join(other)
    }

    fn kept_plugins<'c>(cx: &'c TypeCtx<'_>) -> Option<&'c Kept<Option<PluginFixtures<Self>>>> {
        Some(&cx.fixture_plugins)
    }
}

/// Where pytest's lookup of a name found a fixture: a fixture requesting the name it defines
/// gets the one the lookup finds past that place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum FoundAt {
    /// A class of the test's node (the class or one it derives from, of the class itself or a
    /// class enclosing it): the node's class, by its module and its qualname there.
    Class(String, String),
    /// The namespace of the test file or of a `conftest.py` above it, by its module.
    Module(String),
    /// A plugin `pytest_plugins` loads.
    Plugin,
}

/// The fixture functions of the project pytest may call for a name, each once per place the
/// lookup found it at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FixtureFunctions(pub Vec<(FuncKey, FoundAt)>);

impl Binding for FixtureFunctions {
    fn of_fixture(_: &TypeCtx<'_>, module: &str, fixture: &Fixture, at: FoundAt) -> Option<Self> {
        let key = FuncKey {
            module: module.to_owned(),
            qualname: fixture.function.clone(),
        };
        Some(Self(vec![(key, at)]))
    }

    /// pytest's own fixtures are no functions of the project.
    fn builtin(_: &TypeCtx<'_>, _: &str) -> Option<Self> {
        None
    }

    fn either(mut self, other: &Self) -> Option<Self> {
        for key in &other.0 {
            if !self.0.contains(key) {
                self.0.push(key.clone());
            }
        }
        Some(self)
    }

    fn kept_plugins<'c>(_: &'c TypeCtx<'_>) -> Option<&'c Kept<Option<PluginFixtures<Self>>>> {
        None
    }
}

/// The plugin modules giving a fixture of one name ([`TypeCtx::plugin_fixtures`]).
#[derive(Clone)]
pub(super) struct PluginFixtures<A = Ty> {
    found: Vec<PluginFixture<A>>,
    /// One `pytest_plugins` names every plugin found, and no other names any of them: pytest
    /// registers them in its order, so the last one gives the fixture.
    one_list: bool,
}

/// A fixture a plugin module of `pytest_plugins` registers.
#[derive(Clone)]
pub(super) struct PluginFixture<A> {
    /// The entry of `pytest_plugins` that registers it.
    plugin: String,
    /// The module defining the fixture function, which a module binding it registers under its
    /// own name, and the function's qualname.
    module: String,
    function: String,
    answer: A,
}

/// The names a module binds by the fqn of their object, each with its place in
/// [`bindings`] order ([`TypeCtx::bindings_by_target`]).
pub(super) type BindingIndex = FxHashMap<String, Vec<(usize, String)>>;

/// What one place of the lookup gives for a name.
#[derive(Clone)]
pub(super) enum Step {
    /// The fixture of the module named first.
    Found(String, Fixture),
    /// The name is bound to something heki cannot tell is no fixture: the lookup stops.
    Open,
    /// Nothing of that name here.
    Next,
}

/// What a module may register as a fixture of a name: a fixture of that name it defines, or the
/// object it binds the name to ([`bindings`]).
enum Candidate<'d> {
    Defined(&'d Fixture),
    Bound(&'d str),
}

/// What a module-level name bound to an object of the project registers ([`bindings`]).
enum Bound {
    /// The fixture function of the module named first.
    Fixture(String, Fixture),
    /// A function or class that is no fixture, or a module: nothing.
    Nothing,
    /// An object outside the project, or one heki cannot tell is no fixture.
    Unknown,
}

impl ProjectDecls {
    /// The modules registering a fixture function of another module by a name they bind to it
    /// ([`bindings`]), by [`binder_key`] of the function: a test requesting it there looks its
    /// parameters up from that module.
    pub(super) fn fixture_binders(&self) -> FxHashMap<String, Vec<String>> {
        let plugins = plugin_modules(self.modules.values().map(|m| &**m));
        let mut out: FxHashMap<String, Vec<String>> = FxHashMap::default();
        for m in self.modules.values() {
            if !registers(m, plugins.as_ref()) {
                continue;
            }
            for (_, target) in bindings(m) {
                let object = self.object_named(target, super::Asker::Production);
                let Some(source) = module_prefix(&object, |s| self.module(s).is_some()) else {
                    continue;
                };
                let qualname = object[source.len()..].strip_prefix('.');
                let defines = (self.module(source)).and_then(|d| d.pytest.as_deref());
                if source != m.module_name
                    && qualname.is_some_and(|q| defines.is_some_and(|d| d.defined_by(q).is_some()))
                {
                    (out.entry(binder_key(&object)).or_default()).push(m.module_name.clone());
                }
            }
        }
        out
    }

    /// The modules whose pytest declarations mention `name` (a fixture of that name, a
    /// parametrize naming it; [`ANY_NAME`], [`GENERATE_TESTS`]), or that bind it while pytest
    /// registers their fixtures ([`indexed_names`]).
    fn pytest_modules(&self, name: &str) -> &[String] {
        self.read(|k| k.note(KeyKind::PytestName, name));
        self.pytest_modules.get(name).map_or(&[], Vec::as_slice)
    }
}

impl TypeCtx<'_> {
    /// The type of parameter `i` of `f` as pytest binds it to a fixture, when `f` is a test
    /// default discovery collects or a fixture, and the parameter has no default and no annotation
    /// naming a class. One naming none (`mocker: Any`), which pytest does not read, leaves it the
    /// catalog's fixture where no module gives the name another. A test's parameter gets the
    /// fixture the lookup from the test finds (its class, the classes enclosing it and their bases,
    /// its module, the `conftest.py` of each directory up to the project root, the project modules
    /// `pytest_plugins` names, then the catalog). A fixture's parameter is looked up from each test
    /// requesting it, where another fixture of the name may be the nearest: the lookup from the
    /// fixture's own place, joined with every other fixture of the project with that name.
    pub(crate) fn fixture_param(&self, f: &IrFunction, i: usize) -> Option<Ty> {
        let (name, annotation) = (&*f.params[i].name, f.params[i].annotation.as_deref());
        if annotation.is_some_and(|a| self.annotation_names_class(f, a))
            || annotation.is_some() && !self.project.pytest_modules(name).is_empty()
        {
            return None;
        }
        let (own, mut requester) = self.fixture_request(f, i)?;
        requester.overriding = own.filter(|fixture| fixture.name == name);
        let nearest = self.fixture_lookup(name, &requester)?;
        let Some(own) = own else {
            return Some(nearest);
        };
        // Any other fixture of the name may be the one a test requesting this fixture sees, and
        // so may what the lookup finds from a module registering it by binding it. A fixture of
        // a module requesting the name it defines is given the one before it, which the lookup
        // from its own place finds whichever test requests it; a class's may be collected on a
        // subclass's node beside others of the name.
        let named = match requester.overriding {
            Some(fixture) if fixture.owner.is_none() => None,
            _ => self.fixtures_named(name)?,
        };
        let others = [named, self.binders_lookup(own, name)?];
        (others.into_iter().flatten()).try_fold(nearest, |joined, ty| joined.join(&ty))
    }

    /// The fixture `f` defines (`None` for a test) and who requests, for parameter `i` of `f`
    /// when pytest binds that parameter to a fixture: the parameter has no default and is no
    /// `*args` or `**kwargs`, and `f` is a collected `def` test or a fixture, no parametrize mark
    /// names the parameter.
    fn fixture_request<'f>(
        &'f self,
        f: &'f IrFunction,
        i: usize,
    ) -> Option<(Option<&'f Fixture>, Requester<'f>)> {
        let p = &f.params[i];
        if !fixture_bindable(p) || !self.kb.pytest_discovery_known() {
            return None;
        }
        let pytest = self.module.pytest.as_deref();
        let own = self.own_fixture(f);
        let name = p.name.as_str();
        let requester = match own {
            Some(fixture) => {
                let marks_only = self.marks_only(f, self.module, true);
                if fixture.is_async || !marks_only || self.any_test_may_parametrize(name) {
                    return None;
                }
                Requester {
                    module: self.module_name(),
                    class: (f.owner_class_qualname.as_deref())
                        .map(|class| (self.module_name(), class)),
                    overriding: None,
                }
            }
            None => {
                let requester = self.collected_test(f)?;
                // Only a plugin heki does not read runs an `async def` test.
                if f.kind != FunctionKind::Sync {
                    return None;
                }
                let parametrized = pytest.is_some_and(|d| d.parametrizes(name))
                    || self.marks_parametrize(f, &requester, name)
                    || self.aliased_marks(name).any(|m| m == requester.module);
                if parametrized || self.generates_tests_for(requester.module) {
                    return None;
                }
                requester
            }
        };
        Some((own, requester))
    }

    /// The fixtures pytest calls for each test it collects from the module
    /// ([`Self::collected_tests`]), and those it calls for them in turn. A test requests each
    /// name once: by its parameters, then by the `usefixtures` marks of the test, its classes and
    /// its module, then as an autouse fixture in its scope. A `unittest.TestCase` method has no
    /// parameters pytest fills, and a test of a class with a base heki does not read requests
    /// nothing heki can tell. A name a parametrize mark of the test or its classes gives a value
    /// directly is the test's own value, for which pytest calls no fixture, in the fixtures it
    /// calls too. pytest looks the names of a fixture's parameters up from the test, so the
    /// fixture gets the one the test sees, and a fixture requesting the name it defines gets the
    /// one before it from where the lookup found it. A name heki cannot look up has none, and a
    /// test or fixture with decorators other than marks requests none by its parameters.
    /// `function_of` gives the functions of the project.
    pub(crate) fn fixture_requests<'f>(
        &self,
        function_of: &dyn Fn(&FuncKey) -> Option<&'f IrFunction>,
    ) -> ModuleTests {
        let mut closure = TestClosure::default();
        let mut tests = Vec::new();
        let module = self.module_name();
        let pytest = self.module.pytest.as_deref();
        let module_wide: OnceCell<Vec<(String, RequestedBy)>> = OnceCell::new();
        let mut class_wide: FxHashMap<ClassPlace, ClassMarks> = FxHashMap::default();
        let collected = self.collected_tests().into_iter();
        let read = collected.filter_map(|test| function_of(&test.function).map(|f| (test, f)));
        for (test, f) in read {
            let mut reached = Vec::new();
            if test.kind == TestKind::Unread {
                tests.push(TestRun::new(test, f, (&closure, &reached), function_of));
                continue;
            }
            let requester = Requester {
                module,
                class: (test.class.as_ref()).map(|(m, c)| (m.as_str(), c.as_str())),
                overriding: None,
            };
            let marks = (test.class.as_ref()).map(|class| {
                &*class_wide
                    .entry(class.clone())
                    .or_insert_with(|| self.class_marks(class, function_of))
            });
            let decls = self.project.module(&test.function.module);
            let own = decls.and_then(|d| d.pytest.as_deref());
            let own_direct = own.and_then(|d| d.direct.get(&f.qualname));
            let class_direct = marks.map(|m| &m.direct);
            let module_direct = pytest.and_then(|d| d.direct.get(""));
            let mut asked: FxHashSet<&str> = (own_direct.into_iter().chain(class_direct))
                .chain(module_direct)
                .flatten()
                .map(String::as_str)
                .collect();
            let skipped = asked.clone();
            let marks_only = decls.is_some_and(|d| self.marks_only(f, d, false));
            let params = (f.params.iter())
                .filter(|p| test.kind == TestKind::Pytest && marks_only && fixture_bindable(p))
                .map(|p| (p.name.clone(), RequestedBy::Parameter));
            let imported = decls.map_or_else(Vec::new, |d| {
                self.imported_mark_uses(Some(f), &f.qualname, d)
            });
            let own_uses = (own
                .and_then(|d| d.uses.get(&f.qualname))
                .into_iter()
                .flatten())
            .chain(&imported)
            .map(|name| (name.clone(), RequestedBy::Usefixtures));
            let class_uses = marks.into_iter().flat_map(|m| m.requests.iter().cloned());
            let module_uses = module_wide
                .get_or_init(|| self.module_requests())
                .iter()
                .cloned();
            let names: Vec<(String, RequestedBy)> = params
                .chain(own_uses)
                .chain(class_uses)
                .chain(module_uses)
                .collect();
            let mut starts = Vec::new();
            for (name, by) in &names {
                if asked.insert(name) {
                    let found = closure.fixtures_for(self, &requester, name, None);
                    closure.record(&test.function, name, *by, &found);
                    starts.extend(found);
                }
            }
            let budget = Budget::unmetered("fixture closure");
            let next = |g: usize, next: &mut Vec<usize>| {
                let (key, fixture, _) = closure.nodes[g].clone();
                let read = function_of(&key).zip(self.project.module(&key.module));
                let params = read.into_iter().flat_map(|(function, decls)| {
                    let marks_only = self.marks_only(function, decls, true);
                    (function.params.iter()).filter(move |p| marks_only && fixture_bindable(p))
                });
                for p in params.filter(|p| !skipped.contains(&*p.name)) {
                    let overriding = (p.name == fixture.name).then_some(g);
                    let found = closure.fixtures_for(self, &requester, &p.name, overriding);
                    closure.record(&key, &p.name, RequestedBy::Parameter, &found);
                    next.extend(found);
                }
            };
            // An unmetered walk ends known: the requests are recorded on the way.
            let _ = walk::reach(&budget, starts, next, |g| {
                reached.push(g);
                Visit::<()>::Expand
            });
            tests.push(TestRun::new(test, f, (&closure, &reached), function_of));
        }
        let requests = (closure.edges.into_iter())
            .map(|((requester, name), (by, fixtures))| FixtureRequest {
                requester,
                name,
                by,
                fixtures: fixtures.into_iter().collect(),
            })
            .collect();
        ModuleTests { requests, tests }
    }

    /// Every decorator of `f` (a function of `decls`) is one of pytest's marks, or with
    /// `fixtures` the fixture decorator: pytest reads its signature as written.
    fn marks_only(&self, f: &IrFunction, decls: &ModuleDecls, fixtures: bool) -> bool {
        (f.decorators.iter())
            .all(|d| (fixtures && is_fixture_decorator(d, decls)) || self.is_mark_in(d, decls))
    }

    /// The decorator `text` of a function of `decls` is a mark: one of pytest's, or a name a
    /// module binds to one ([`PytestDecls::named_marks`]), `decls` itself or the one it imports
    /// the name from.
    fn is_mark_in(&self, text: &str, decls: &ModuleDecls) -> bool {
        is_mark(text, decls) || self.named_mark(text, decls).is_some()
    }

    /// The fixture names the mark a module binds to the name the decorator `text` of a function
    /// of `decls` reads requests ([`PytestDecls::named_marks`]).
    fn named_mark<'d>(
        &'d self,
        text: &str,
        decls: &'d ModuleDecls,
    ) -> Option<&'d SmallSet<String>> {
        let head = decorator_parts(text).0;
        let own = decls
            .pytest
            .as_deref()
            .and_then(|d| d.named_marks.get(head));
        own.or_else(|| {
            let object = decls.resolve_dotted(head, false)?;
            let (module, source) = self.project_module_of(&object)?;
            let name = object[module.len()..].strip_prefix('.')?;
            source.pytest.as_deref()?.named_marks.get(name)
        })
    }

    /// The fixture names the marks another module binds to names request, for the decorators of
    /// `body` (a function or class body of `decls`, at `place`) and the `pytestmark` at `place`
    /// reading those names ([`PytestDecls::imported_marks`]): the module's own names applied
    /// theirs when its declarations were read ([`PytestDecls::uses`]).
    fn imported_mark_uses(
        &self,
        body: Option<&IrFunction>,
        place: &str,
        decls: &ModuleDecls,
    ) -> Vec<String> {
        let pytest = decls.pytest.as_deref();
        let own = pytest.map(|d| &d.named_marks);
        let decorators = (body.into_iter().flat_map(|f| &f.decorators))
            .filter(|d| own.is_none_or(|own| !own.contains_key(decorator_parts(d).0)));
        let held = pytest
            .and_then(|d| d.imported_marks.get(place))
            .into_iter()
            .flatten();
        (decorators.chain(held))
            .filter_map(|d| self.named_mark(d, decls))
            .flatten()
            .cloned()
            .collect()
    }

    /// The tests pytest's default discovery collects from the module when it is a test file: each
    /// module-level name it binds (by a definition, an import, an alias, or a star import of a
    /// project module) to a project function `test*` that is no fixture, or to a project class
    /// `Test*` (a `unittest.TestCase` of any name) with the methods `test*` it has by MRO and the
    /// classes `Test*` its body defines, in turn. A `__test__` set false on the module, on a
    /// class (or a base it inherits it from), or on a function leaves it out, and one set true
    /// collects a class whatever its name. pytest skips a class other than a `unittest.TestCase`
    /// with an `__init__` or `__new__`.
    pub(crate) fn collected_tests(&self) -> Vec<CollectedTest> {
        let module = self.module_name();
        let off = |decls: &ModuleDecls, place: &str| {
            let flag = decls
                .pytest
                .as_deref()
                .and_then(|d| d.test_flags.get(place));
            flag == Some(&false)
        };
        if !self.kb.pytest_discovery_known() || !collected_file(self.module) || off(self.module, "")
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut fixtures = FixtureFunctionsByModule::default();
        let imported = !self.kb.skips_imported_tests;
        let names = self.module_level_names().into_iter();
        for (name, star) in names {
            let object = (self.project).object_named(&format!("{module}.{name}"), self.asker());
            let bound = match star {
                Some(star) => TestBinding::StarImport(star),
                None if self.module.functions.contains_key(&name)
                    || self.module.classes.contains_key(&name) =>
                {
                    TestBinding::Defined
                }
                None => match self.project_module_of(&object) {
                    Some((source, _)) => TestBinding::Import(source.to_owned()),
                    None => continue,
                },
            };
            if !imported && bound != TestBinding::Defined {
                continue;
            }
            if self.project.is_project_class(&object) {
                self.collect_classes((object, vec![name]), &bound, (&mut out, &mut fixtures));
                continue;
            }
            let Some((source, decls)) = self.project_module_of(&object) else {
                continue;
            };
            let Some(qualname) = object[source.len()..].strip_prefix('.') else {
                continue;
            };
            let fixture = (decls.pytest.as_deref()).and_then(|d| d.defined_by(qualname));
            if name.starts_with("test")
                && decls.functions.contains_key(qualname)
                && fixture.is_none()
                && !off(decls, qualname)
            {
                out.push(CollectedTest {
                    module: module.to_owned(),
                    names: vec![name],
                    function: FuncKey {
                        module: source.to_owned(),
                        qualname: qualname.to_owned(),
                    },
                    class: None,
                    bound,
                    kind: TestKind::Pytest,
                });
            }
        }
        out
    }

    /// The names the module binds at module level that pytest may collect: its classes and
    /// functions, the names it imports or aliases, and the names its star imports of project
    /// modules bind (their `__all__`, else their public names), each with the module of the
    /// star import binding it.
    fn module_level_names(&self) -> SmallMap<String, Option<String>> {
        let top = |m: &ModuleDecls| {
            let defined = (m.functions.keys()).chain(m.classes.keys());
            (defined.chain(m.imports.keys()).chain(m.aliases.keys()))
                .filter(|name| !name.contains('.'))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut out = SmallMap::new();
        let stars = self.module.star_imports.as_deref().unwrap_or_default();
        let sources = (stars.iter()).filter_map(|star| Some((star, self.project.module(star)?)));
        for (star, source) in sources {
            let names: Vec<String> = match source.exports.as_deref() {
                Some(exports) => exports.to_vec(),
                None => top(source)
                    .into_iter()
                    .filter(|n| !n.starts_with('_'))
                    .collect(),
            };
            for name in names {
                out.insert(name, Some(star.clone()));
            }
        }
        out.extend(top(self.module).into_iter().map(|name| (name, None)));
        out
    }

    /// The tests of the class `class` (by fqn) a test file binds, as `bound` says, by the names
    /// `names`, and of the classes nested in it, in turn: one walk down the nesting (`test
    /// classes`).
    fn collect_classes(
        &self,
        class: (String, Vec<String>),
        bound: &TestBinding,
        (out, fixtures): (&mut Vec<CollectedTest>, &mut FixtureFunctionsByModule),
    ) {
        let mut classes = vec![class];
        let next = |k: usize, next: &mut Vec<usize>| {
            let (class, names) = classes[k].clone();
            for inner in self.collect_class(&class, (&names, bound), (out, fixtures)) {
                next.push(classes.len());
                classes.push(inner);
            }
        };
        // An unmetered walk ends known: the tests are collected on the way.
        let budget = Budget::unmetered("test classes");
        let _ = walk::reach(&budget, [0], next, |_| Visit::<()>::Expand);
    }

    /// The tests of the class `class` (by fqn) a test file binds, as `bound` says, by the names
    /// `names` (the class's, and those of the classes its node is nested in), and the classes
    /// `Test*` its body defines, each by fqn with its names: see [`Self::collected_tests`].
    fn collect_class(
        &self,
        class: &str,
        (names, bound): (&[String], &TestBinding),
        (out, fixtures): (&mut Vec<CollectedTest>, &mut FixtureFunctionsByModule),
    ) -> Vec<(String, Vec<String>)> {
        let mro = self.project.mro_of(class);
        let unittest = mro.iter().any(|c| UNITTEST_CASES.contains(&c.as_str()));
        let project: Vec<(&str, &str, &ModuleDecls)> = (mro.iter())
            .filter(|c| self.project.is_project_class(c))
            .filter_map(|c| {
                let (module, decls) = self.project_module_of(c)?;
                Some((module, c[module.len()..].strip_prefix('.')?, decls))
            })
            .collect();
        let flag = (project.iter()).find_map(|(_, qualname, decls)| {
            decls.pytest.as_deref()?.test_flags.get(*qualname).copied()
        });
        let named = names.last().is_some_and(|n| n.starts_with("Test"));
        let constructed = ["__init__", "__new__"]
            .iter()
            .any(|m| self.project.mro_method(class, m).is_some());
        let collected = flag.unwrap_or(named || unittest)
            && !self.abstract_class(class, &mro, &project)
            && (unittest || !constructed);
        let outside = (mro.iter()).any(|c| {
            c != "builtins.object"
                && !UNITTEST_CASES.contains(&c.as_str())
                && !self.project.is_project_class(c)
        });
        let kind = match (unittest, outside) {
            (_, true) => TestKind::Unread,
            (true, false) => TestKind::Unittest,
            (false, false) => TestKind::Pytest,
        };
        let Some(&(module, qualname, decls)) = project.first().filter(|_| collected) else {
            return Vec::new();
        };
        let mut methods = SmallSet::new();
        for (_, owner, decls) in &project {
            let prefix = format!("{owner}.");
            let members = (decls.functions.range(prefix.clone()..))
                .map(|(q, _)| q)
                .take_while(|q| q.starts_with(&prefix));
            let own = members.filter_map(|q| Some(&q[prefix.len()..]).filter(|n| !n.contains('.')));
            methods.extend(own.filter(|n| n.starts_with("test")));
        }
        let found = (methods.into_iter())
            .filter_map(|method| Some((method, self.project.mro_method(class, method)?)));
        for (method, function) in found {
            let defining = fixtures.entry(function.module.clone()).or_insert_with(|| {
                let pytest =
                    (self.project.module(&function.module)).and_then(|d| d.pytest.as_deref());
                let all = pytest
                    .into_iter()
                    .flat_map(|d| d.fixtures.values().flat_map(SmallMap::values));
                all.map(|f| f.function.clone()).collect()
            });
            if defining.contains(&function.qualname) {
                continue;
            }
            let mut names = names.to_vec();
            names.push(method.to_owned());
            out.push(CollectedTest {
                module: self.module_name().to_owned(),
                names,
                function,
                class: Some((module.to_owned(), qualname.to_owned())),
                bound: bound.clone(),
                kind,
            });
        }
        if unittest {
            return Vec::new();
        }
        let prefix = format!("{qualname}.");
        let nested = (decls.classes.range(prefix.clone()..))
            .map(|(q, _)| q)
            .take_while(|q| q.starts_with(&prefix))
            .filter(|q| !q[prefix.len()..].contains('.'));
        let inner = nested.map(|inner| {
            let mut names = names.to_vec();
            names.push(inner[prefix.len()..].to_owned());
            (format!("{module}.{inner}"), names)
        });
        inner.collect()
    }

    /// Whether the class `class`, of the MRO `mro` and the project classes `project` on it, is
    /// abstract, which pytest does not collect (`inspect.isabstract`): `abc.ABCMeta` makes it, and
    /// a method of it is an `@abstractmethod` no class before on the MRO overrides.
    fn abstract_class(
        &self,
        class: &str,
        mro: &[String],
        project: &[(&str, &str, &ModuleDecls)],
    ) -> bool {
        let abc_meta = |(_, qualname, decls): &&(&str, &str, &ModuleDecls)| {
            let decl = decls.classes.get(*qualname);
            decl.and_then(|c| c.metaclass.as_deref()) == Some("abc.ABCMeta")
        };
        if !(mro.iter().any(|c| c == "abc.ABC") || project.iter().any(|c| abc_meta(&c))) {
            return false;
        }
        let abstract_method = |key: &FuncKey| {
            let decls = self.project.module(&key.module);
            decls
                .and_then(|d| d.functions.get(&key.qualname))
                .is_some_and(|f| f.is_abstract)
        };
        project.iter().any(|(_, owner, decls)| {
            let prefix = format!("{owner}.");
            let members = (decls.functions.range(prefix.clone()..))
                .take_while(|(q, _)| q.starts_with(&prefix))
                .filter(|(q, f)| f.is_abstract && !q[prefix.len()..].contains('.'));
            members.map(|(q, _)| &q[prefix.len()..]).any(|name| {
                (self.project.mro_method(class, name)).is_some_and(|key| abstract_method(&key))
            })
        })
    }

    /// The names a test of the module requests whatever its class: those of its module's
    /// `usefixtures` marks in `pytestmark`, and the autouse fixtures of its module, of the
    /// `conftest.py` files above it, and of the plugins `pytest_plugins` names.
    fn module_requests(&self) -> Vec<(String, RequestedBy)> {
        let module = self.module_name();
        let imported = self.imported_mark_uses(None, "", self.module);
        let used = (self.module.pytest.iter())
            .flat_map(|d| d.uses.get("").into_iter().flatten())
            .chain(&imported);
        let declaring =
            (self.project.pytest_modules(PLUGINS).iter()).filter_map(|m| self.project.module(m));
        let plugins = plugin_modules(declaring).unwrap_or_default();
        let places = (std::iter::once(module.to_owned()).chain(self.conftests(module))).chain(
            (plugins.into_iter())
                .filter(|p| !pytest_own(p))
                .map(str::to_owned),
        );
        let autouse = (places.filter_map(|m| self.project.module(&m)))
            .flat_map(|decls| self.autouse_at(decls));
        (used.map(|name| (name.clone(), RequestedBy::Usefixtures)))
            .chain(autouse.map(|name| (name, RequestedBy::Autouse)))
            .collect()
    }

    /// The marks of the project classes whose marks and fixtures apply to the tests of the class
    /// `class` of `module` ([`Self::node_classes`]) on a test's node, and the autouse fixtures of each of
    /// pytest's class nodes: the fixtures its class's attributes hold by MRO, so that a class
    /// defining a fixture of the name an autouse fixture of a base has turns it off.
    fn class_marks<'f>(
        &self,
        (module, class): &ClassPlace,
        function_of: &dyn Fn(&FuncKey) -> Option<&'f IrFunction>,
    ) -> ClassMarks {
        let mut out = ClassMarks::default();
        let mut autouse = Vec::new();
        for node in enclosing_classes(module, class) {
            let mut held = FxHashSet::default();
            let classes = (self.project.mro_of(&node).into_iter())
                .filter(|c| self.project.is_project_class(c));
            let places = classes.filter_map(|c| {
                let (module, decls) = self.project_module_of(&c)?;
                let owner = c[module.len()..].strip_prefix('.').unwrap_or(&c).to_owned();
                let body = function_of(&FuncKey {
                    module: module.to_owned(),
                    qualname: owner.clone(),
                });
                let imported = self.imported_mark_uses(body, &owner, decls);
                Some((owner, decls.pytest.as_deref()?, imported))
            });
            for (owner, pytest, imported) in places {
                let marked = pytest
                    .uses
                    .get(&owner)
                    .into_iter()
                    .flatten()
                    .chain(&imported);
                (out.requests).extend(marked.map(|name| (name.clone(), RequestedBy::Usefixtures)));
                out.direct
                    .extend(pytest.direct.get(&owner).into_iter().flatten().cloned());
                let defined = pytest.fixtures.values().flat_map(SmallMap::values);
                let own = defined.filter(|f| f.owner.as_deref() == Some(&owner));
                let visible = own.filter(|f| held.insert(f.name.clone()));
                let on = visible.filter(|f| f.autouse);
                autouse.extend(on.map(|f| (f.name.clone(), RequestedBy::Autouse)));
            }
        }
        out.requests.extend(autouse);
        out
    }

    /// The names of the autouse fixtures `decls` registers at module level: those it defines,
    /// and those it binds by name (`from fixtures import reset`), under the name pytest
    /// registers each by.
    fn autouse_at(&self, decls: &ModuleDecls) -> Vec<String> {
        let defined = (decls.pytest.iter())
            .flat_map(|d| d.fixtures.values().flat_map(SmallMap::values))
            .filter(|f| f.autouse && f.owner.is_none())
            .map(|f| f.name.clone());
        let bound = bindings(decls).filter_map(|(name, target)| match self.bound_fixture(target) {
            Bound::Fixture(_, f) if f.autouse => {
                Some(if f.renamed { f.name } else { name.clone() })
            }
            _ => None,
        });
        defined.chain(bound).collect()
    }

    /// The fixture of the module's declarations `f` defines.
    fn own_fixture(&self, f: &IrFunction) -> Option<&Fixture> {
        let pytest = self.module.pytest.as_deref()?;
        let fixture = fixture_of(f, self.module)?;
        (pytest.fixture(fixture.owner.as_deref(), &fixture.name))
            .filter(|fixture| fixture.function == f.qualname)
    }

    /// Whether pytest gives parameter `i` of the collected test `f` a fixture value each test
    /// builds itself: a project fixture of that name exists, and every project fixture of the
    /// name, and every one a module binds to it, has function scope. The parameter may carry an
    /// annotation. What such a fixture returns is not read: one that hands out a global is still
    /// a new value to this answer.
    pub fn fixture_value_is_new(&self, f: &IrFunction, i: usize) -> bool {
        // A fixture's own dependency stays cached for the rest of the test, which gets the same
        // value: it outlives the fixture's call.
        matches!(self.fixture_request(f, i), Some((None, _)))
            && self.fixtures_named_all(&f.params[i].name, |fixture| !fixture.shared_scope)
                == Some(true)
    }

    /// The join of what the lookup of `name` finds from each module registering the fixture
    /// `own` of this module by binding it ([`ProjectDecls::fixture_binders`]), `Some(None)` when
    /// none does: the module and the `conftest.py` files above it for a test file or a
    /// `conftest.py`, then the plugins and pytest's own fixtures; only those for a plugin, whose
    /// fixtures every test sees. pytest may collect a test of such a module before a plugin
    /// another module loads, so each plugin may be registered or not. A fixture requesting the
    /// name it defines starts past the module. Each place is a step of a budget proportional to
    /// the module.
    fn binders_lookup(&self, own: &Fixture, name: &str) -> Option<Option<Ty>> {
        let fqn = format!("{}.{}", self.module_name(), own.function);
        let binders = self.project.pytest_modules(&binder_key(&fqn));
        if binders.is_empty() {
            return Some(None);
        }
        let budget = self.fixture_budget("fixture binders");
        let mut joined: Option<Ty> = None;
        for binder in binders {
            let decls = self.project.module(binder)?;
            let places = match scoped(decls) {
                true => std::iter::once(binder.clone())
                    .chain(self.conftests(binder))
                    .collect(),
                false => Vec::new(),
            };
            let mut found = None;
            let places = (places.iter().enumerate())
                .filter_map(|(n, p)| Some((n, self.project.module(p)?, p)));
            for (n, decls, place) in places {
                if !budget.take(1) {
                    return None;
                }
                if n == 0 && own.name == name {
                    continue;
                }
                match self.module_step(place, decls, name) {
                    Step::Found(m, f) => {
                        found = Some(self.fixture_ty(&m, &f)?);
                        break;
                    }
                    Step::Open => return None,
                    Step::Next => {}
                }
            }
            let ty = match found {
                Some(ty) => Some(ty),
                None => self.session_lookup(name)?,
            };
            joined = match (joined, ty) {
                (Some(before), Some(ty)) => Some(before.join(&ty)?),
                (before, ty) => before.or(ty),
            };
        }
        Some(joined)
    }

    /// Visits each project fixture pytest may register as `name` (each fixture of that name,
    /// and each fixture a module binds to the name, once per module); `None` when a visit
    /// gives `None`, a binding is unreadable, or the budget is spent.
    fn each_fixture_named(
        &self,
        name: &str,
        visit: &mut dyn FnMut(&str, &Fixture) -> Option<()>,
    ) -> Option<()> {
        let budget = self.fixture_budget("fixture joins");
        for module in self.project.pytest_modules(name) {
            let decls = self.project.module(module)?;
            let defined = (decls.pytest.iter().flat_map(|d| d.named(name))).map(Candidate::Defined);
            let bound = binding(decls, name).map(|target| Candidate::Bound(target));
            for candidate in defined.chain(bound) {
                if !budget.take(1) {
                    return None;
                }
                match candidate {
                    Candidate::Defined(other) => visit(module, other)?,
                    // A renamed fixture registers by its `name=`, under which its own module
                    // is listed.
                    Candidate::Bound(target) => match self.bound_fixture(target) {
                        Bound::Fixture(source, other) if !other.renamed => {
                            visit(&source, &other)?;
                        }
                        Bound::Fixture(..) | Bound::Nothing => {}
                        Bound::Unknown => return None,
                    },
                }
            }
        }
        Some(())
    }

    /// Whether `test` holds for every project fixture pytest may register as `name`, and there
    /// is one; `None` when the fixtures cannot be read.
    fn fixtures_named_all(&self, name: &str, test: impl Fn(&Fixture) -> bool) -> Option<bool> {
        let mut seen = false;
        let mut all = true;
        self.each_fixture_named(name, &mut |_, fixture| {
            seen = true;
            all &= test(fixture);
            Some(())
        })?;
        Some(seen && all)
    }

    /// The join of the types of every project fixture pytest may register as `name` (the
    /// fixture asking among them, which only widens it; `Some(None)` when there is none): each
    /// fixture of that name, and each fixture a module binds to the name ([`bindings`]), once
    /// per module. Each fixture visited is a step of a budget proportional to the module:
    /// fixtures of one name in many modules that all request it would otherwise make every
    /// module join all of them.
    fn fixtures_named(&self, name: &str) -> Option<Option<Ty>> {
        if let Some(joined) = self.fixture_joins.borrow().get(name) {
            return joined.clone();
        }
        let mut joined: Option<Ty> = None;
        let visited = self.each_fixture_named(name, &mut |module, fixture| {
            let ty = self.fixture_ty(module, fixture)?;
            joined = Some(match joined.take() {
                Some(before) => before.join(&ty)?,
                None => ty,
            });
            Some(())
        });
        let joined = visited.map(|()| joined);
        (self.fixture_joins.borrow_mut()).insert(name.to_owned(), joined.clone());
        joined
    }

    /// Where the lookup of the test `f` starts, when pytest's default discovery collects it: a
    /// `def test*` or `async def test*` at module level of a `test_*.py` or `*_test.py` module,
    /// or a method `test*` of a class `Test*` that has no `__init__` or `__new__` and derives
    /// from project classes only (pytest passes no fixtures to a `unittest.TestCase`). Every
    /// decorator is one of pytest's marks.
    fn collected_test<'f>(&'f self, f: &'f IrFunction) -> Option<Requester<'f>> {
        let module = self.module_name();
        let marks_only = self.marks_only(f, self.module, false);
        if !collected_file(self.module)
            || !marks_only
            || !matches!(f.kind, FunctionKind::Sync | FunctionKind::Async)
            || !f.name.starts_with("test")
        {
            return None;
        }
        let class = match &f.owner_class_qualname {
            None if f.qualname == f.name => None,
            Some(class) if f.qualname == format!("{class}.{}", f.name) => Some(class.as_str()),
            _ => return None,
        };
        if let Some(class) = class {
            let test_class = class.split('.').all(|part| part.starts_with("Test"));
            // pytest collects a nested class only through each class enclosing it, and a base
            // outside the project of any of them may hold fixtures or marks of the test.
            let collected = enclosing_classes(module, class).all(|fqn| {
                let constructed = ["__init__", "__new__"]
                    .iter()
                    .any(|m| self.project.mro_method(&fqn, m).is_some());
                let outside = (self.project.mro_of(&fqn).iter())
                    .any(|c| c != "builtins.object" && !self.project.is_project_class(c));
                !constructed && !outside
            });
            if !test_class || !collected {
                return None;
            }
        }
        Some(Requester {
            module,
            class: class.map(|class| (module, class)),
            overriding: None,
        })
    }

    /// `pytest_generate_tests` may parametrize any parameter of the tests `module` holds: in
    /// the module, in a `conftest.py` above it, or in a module pytest may load as a plugin (any
    /// other module, [`scoped`]), whose hook sees every test.
    fn generates_tests_for(&self, module: &str) -> bool {
        let conftests = self.conftests(module);
        (self.project.pytest_modules(GENERATE_TESTS).iter()).any(|m| {
            m == module
                || conftests.contains(m)
                || self.project.module(m).is_none_or(|d| !scoped(d))
        })
    }

    /// A test anywhere may parametrize the name a fixture requests, which then replaces the
    /// fixture of that name for the test and for every fixture it requests.
    fn any_test_may_parametrize(&self, name: &str) -> bool {
        let names = |m: &String| {
            (self.project.module(m)?.pytest.as_deref()).map(|d| d.may_parametrize(name))
        };
        (self.project.pytest_modules(name).iter()).any(|m| names(m) == Some(true))
            || !self.project.pytest_modules(ANY_NAME).is_empty()
            || !self.project.pytest_modules(GENERATE_TESTS).is_empty()
            || self.aliased_marks(name).next().is_some()
    }

    /// A parametrize mark applying to the test `f` only may name `name`: one decorating it, or
    /// one of its class, of a class enclosing it, or of a project class one of those derives
    /// from ([`Self::node_classes`]).
    fn marks_parametrize(&self, f: &IrFunction, requester: &Requester<'_>, name: &str) -> bool {
        let own = self.module.pytest.as_deref();
        if own.is_some_and(|d| d.marks(&f.qualname, name)) {
            return true;
        }
        let Some((module, class)) = requester.class else {
            return false;
        };
        let classes = self.node_classes(module, class, 0);
        classes.iter().any(|c| {
            self.project_module_of(c).is_none_or(|(module, decls)| {
                let owner = c[module.len()..].strip_prefix('.').unwrap_or(c);
                (decls.pytest.as_deref()).is_some_and(|d| d.marks(owner, name))
            })
        })
    }

    /// The modules whose calls of a name bound to `parametrize` in another module may name
    /// `name` ([`aliased_parametrize`]).
    fn aliased_marks(&self, name: &str) -> impl Iterator<Item = &String> {
        let named = self.project.pytest_modules(&parametrized_key(name));
        named
            .iter()
            .chain(self.project.pytest_modules(&parametrized_key(ANY_NAME)))
    }

    /// The `conftest.py` modules of the directories holding `module`'s file, nearest first:
    /// pytest collects a conftest by its directory ([`PytestDecls::dir`]), whatever name the
    /// layout gives its module, so `src/conftest.py` is one of the tests below `src/` only. A
    /// module without pytest declarations has no directory heki keeps: its conftests are the
    /// ones its package names (`a.b.conftest`, `a.conftest`, `conftest`).
    fn conftests(&self, module: &str) -> Vec<String> {
        let pytest = self
            .project
            .module(module)
            .and_then(|m| m.pytest.as_deref());
        (pytest.into_iter().flat_map(|p| directories_up(&p.dir)))
            .flat_map(|dir| self.project.pytest_modules(&conftest_in(dir)))
            .filter(|c| *c != module)
            .cloned()
            .collect()
    }

    /// The project classes whose marks and fixtures apply to the tests and fixtures of the class
    /// `class` of `module`, nearest first: pytest's collector node of the class and of each
    /// class enclosing it (a nested class's tests see its enclosing classes' marks and
    /// fixtures), each with its project bases by MRO, past the first `skip` nodes.
    fn node_classes(&self, module: &str, class: &str, skip: usize) -> Vec<String> {
        (enclosing_classes(module, class).skip(skip))
            .flat_map(|fqn| self.project.mro_of(&fqn))
            .filter(|c| self.project.is_project_class(c))
            .collect()
    }

    /// What the fixture `name` the lookup from `requester` finds gives.
    fn fixture_lookup<A: Binding>(&self, name: &str, requester: &Requester<'_>) -> Option<A> {
        let skip = requester.overriding;
        // An overriding fixture of a class starts past its class's node.
        let nodes = (requester.class.into_iter()).flat_map(|(module, class)| {
            let nodes = enclosing_classes(module, class).skip(usize::from(skip.is_some()));
            nodes.map(move |node| (module, node))
        });
        for (node_module, node) in nodes {
            let classes = (self.project.mro_of(&node).into_iter())
                .filter(|c| self.project.is_project_class(c));
            for class in classes {
                let (module, decls) = self.project_module_of(&class)?;
                let owner = class[module.len()..].strip_prefix('.')?;
                let defined = (decls.pytest.as_ref()).and_then(|d| d.fixture(Some(owner), name));
                if let Some(fixture) = defined {
                    let node_class = node[node_module.len() + 1..].to_owned();
                    let at = FoundAt::Class(node_module.to_owned(), node_class);
                    return A::of_fixture(self, module, fixture, at);
                }
            }
        }
        let places =
            std::iter::once(requester.module.to_owned()).chain(self.conftests(requester.module));
        let places =
            (places.enumerate()).filter_map(|(n, p)| Some((n, self.project.module(&p)?, p)));
        for (n, decls, place) in places {
            // An overriding fixture defined at module level starts past its module.
            if n == 0 && skip.is_some_and(|f| f.owner.is_none()) {
                continue;
            }
            match self.module_step(&place, decls, name) {
                Step::Found(m, f) => return A::of_fixture(self, &m, &f, FoundAt::Module(place)),
                Step::Open => return None,
                Step::Next => {}
            }
        }
        self.plugin_lookup(name, skip)
    }

    /// What the plugins `pytest_plugins` loads and pytest's own fixtures give for `name`, past
    /// the places of the test. pytest registers a plugin once for the session, and its fixtures
    /// have no place: every test collected after it sees them, before pytest's own. A plugin the
    /// test's module or a `conftest.py` above it loads (or one those load in turn) is registered
    /// before the test; one only another module loads may come after it, so the test may get
    /// pytest's own fixture too, or none (and fail before its body runs). Of two plugins giving
    /// the name, the one registered later wins: the later of one list when no other names
    /// either, else either.
    ///
    /// A fixture overriding the name asks for the fixture it overrides: its own registration is
    /// left out. Another plugin may be registered before or after it, which heki cannot tell,
    /// so the name is open then; with none, the overridden fixture is pytest's own.
    fn plugin_lookup<A: Binding>(&self, name: &str, overriding: Option<&Fixture>) -> Option<A> {
        let PluginFixtures {
            mut found,
            one_list,
        } = self.plugin_fixtures(name)?;
        if let Some(own) = overriding {
            let before = found.len();
            found.retain(|p| !(p.module == self.module_name() && p.function == own.function));
            if found.len() < before {
                return match found.is_empty() {
                    true => A::builtin(self, name),
                    false => None,
                };
            }
        }
        let loaded = self.loaded_plugins();
        let registered = found.iter().any(|p| loaded.contains(&p.plugin));
        self.plugins_then_builtin(name, PluginFixtures { found, one_list }, registered)
    }

    /// What the plugins and pytest's own fixtures give for `name` to a test that may be
    /// collected before or after any plugin is registered (`Some(None)` when nothing does: the
    /// test fails before its body runs).
    fn session_lookup(&self, name: &str) -> Option<Option<Ty>> {
        let found = self.plugin_fixtures(name)?;
        let none = found.found.is_empty() && self.kb.fixture_class(name).is_none();
        match none {
            true => Some(None),
            false => self.plugins_then_builtin(name, found, false).map(Some),
        }
    }

    /// What the fixture `name` among the plugin fixtures `plugins` gives, the last one when one
    /// list orders them, joined with pytest's own fixture unless a plugin is `registered`
    /// before the test.
    fn plugins_then_builtin<A: Binding>(
        &self,
        name: &str,
        plugins: PluginFixtures<A>,
        registered: bool,
    ) -> Option<A> {
        let PluginFixtures {
            mut found,
            one_list,
        } = plugins;
        if one_list {
            found.drain(..found.len().saturating_sub(1));
        }
        let builtin = (!registered).then(|| A::builtin(self, name));
        let mut answers = (found.into_iter().map(|p| p.answer)).chain(builtin.flatten());
        let first = answers.next()?;
        answers.try_fold(first, |joined, a| joined.either(&a))
    }

    /// The project modules a `pytest_plugins` of the project names that give a fixture `name`,
    /// with its type, once per name; `None` when a plugin may give one heki cannot type: a
    /// `pytest_plugins` heki cannot list, an entry naming a module outside the project, a
    /// binding heki cannot tell is no fixture, or a fixture heki cannot type. Each entry of each
    /// `pytest_plugins` is a step of a budget proportional to the module, past which the name is
    /// open.
    fn plugin_fixtures<A: Binding>(&self, name: &str) -> Option<PluginFixtures<A>> {
        let kept = A::kept_plugins(self);
        if let Some(found) = kept.and_then(|kept| kept.borrow().get(name).cloned()) {
            return found;
        }
        let budget = self.fixture_budget("fixture plugins");
        let found = (|| {
            let mut seen = FxHashSet::default();
            let mut found = Vec::new();
            let mut lists = 0;
            for module in self.project.pytest_modules(PLUGINS) {
                let plugins =
                    (self.project.module(module)?.pytest.as_ref()).and_then(|d| d.plugins.as_ref());
                let Some(Plugins::Named(named)) = plugins else {
                    return None;
                };
                let mut names_found = false;
                for entry in named.iter() {
                    if !budget.take(1) {
                        return None;
                    }
                    if pytest_own(entry) {
                        continue;
                    }
                    if !seen.insert(entry) {
                        names_found |= found.iter().any(|p: &PluginFixture<A>| &p.plugin == entry);
                        continue;
                    }
                    let decls = self.project.module(entry)?;
                    match self.module_step(entry, decls, name) {
                        Step::Found(m, f) => {
                            names_found = true;
                            found.push(PluginFixture {
                                plugin: entry.clone(),
                                answer: A::of_fixture(self, &m, &f, FoundAt::Plugin)?,
                                module: m,
                                function: f.function,
                            });
                        }
                        Step::Open => return None,
                        Step::Next => {}
                    }
                }
                lists += usize::from(names_found);
            }
            Some(PluginFixtures {
                one_list: lists == 1,
                found,
            })
        })();
        if let Some(kept) = kept {
            kept.borrow_mut().insert(name.to_owned(), found.clone());
        }
        found
    }

    /// The plugins pytest has loaded before it collects a test of the module (which holds every
    /// requester): those the module's `pytest_plugins` and those of the `conftest.py` files above
    /// it name, and those these name in turn, once per module. Read only after
    /// [`Self::plugin_fixtures`] counted every entry within its budget: this walk visits no more.
    fn loaded_plugins(&self) -> &FxHashSet<String> {
        self.loaded_plugins.get_or_init(|| {
            let module = self.module_name();
            let mut queue: Vec<String> = std::iter::once(module.to_owned())
                .chain(self.conftests(module))
                .collect();
            let mut loaded = FxHashSet::default();
            while let Some(m) = queue.pop() {
                let plugins =
                    (self.project.module(&m)).and_then(|d| d.pytest.as_ref()?.plugins.as_ref());
                let Some(Plugins::Named(named)) = plugins else {
                    continue;
                };
                for plugin in named {
                    if loaded.insert(plugin.clone()) {
                        queue.push(plugin.clone());
                    }
                }
            }
            loaded
        })
    }

    /// What `module` (declared `decls`) gives for the fixture `name` at module level, where a name the module binds
    /// to a fixture of another module registers it ([`bindings`]): by that name, or by the
    /// fixture's `name=`.
    fn module_step(&self, module: &str, decls: &ModuleDecls, name: &str) -> Step {
        let defined = (decls.pytest.as_ref()).and_then(|d| d.fixture(None, name));
        let found = |fixture: &Fixture| Step::Found(module.to_owned(), fixture.clone());
        let step = defined.map_or_else(|| self.bound_step(decls, name), found);
        match (step, self.renamed_binding(module, decls, name)) {
            (step, Step::Next) => step,
            (Step::Next, found) => found,
            // Two names of the module register the name: which pytest keeps depends on their
            // order in the module's namespace.
            _ => Step::Open,
        }
    }

    /// What the module-level name `name` of `decls` registers as itself: a fixture it binds
    /// that `name=` does not rename.
    fn bound_step(&self, decls: &ModuleDecls, name: &str) -> Step {
        if decls.functions.contains_key(name) || decls.classes.contains_key(name) {
            return Step::Next;
        }
        let Some(target) = binding(decls, name) else {
            return if decls.binds(name) {
                Step::Open
            } else {
                Step::Next
            };
        };
        match self.bound_fixture(target) {
            Bound::Fixture(source, f) if !f.renamed || f.name == name => Step::Found(source, f),
            Bound::Fixture(..) | Bound::Nothing => Step::Next,
            Bound::Unknown => Step::Open,
        }
    }

    /// The fixture renamed `name` by its `name=` that `decls` (the module `module`) binds to
    /// another name (`from fixtures import custom` of `@pytest.fixture(name="tmp_path") def
    /// custom()`), once per module and name, from the module's names by object
    /// ([`Self::bindings_by_target`]).
    fn renamed_binding(&self, module: &str, decls: &ModuleDecls, name: &str) -> Step {
        let key = (module.to_owned(), name.to_owned());
        if let Some(step) = self.fixture_renames.borrow().get(&key) {
            return step.clone();
        }
        let renamed: Vec<(String, &String, &Fixture)> = (self.project.pytest_modules(name).iter())
            .filter_map(|m| {
                let f = self
                    .project
                    .module(m)?
                    .pytest
                    .as_deref()?
                    .fixture(None, name)?;
                f.renamed.then(|| (format!("{m}.{}", f.function), m, f))
            })
            .collect();
        let step = if renamed.is_empty() {
            Step::Next
        } else {
            self.bound_to_one_of(module, decls, name, &renamed)
        };
        (self.fixture_renames.borrow_mut()).insert(key, step.clone());
        step
    }

    /// The fixture of `renamed` (by fqn, with its module) that a name of `decls` (the module
    /// `module`) other than `name` is bound to, the first such name in [`bindings`] order.
    fn bound_to_one_of(
        &self,
        module: &str,
        decls: &ModuleDecls,
        name: &str,
        renamed: &[(String, &String, &Fixture)],
    ) -> Step {
        if !self.fixture_bindings.borrow().contains_key(module) {
            let index = self.bindings_by_target(decls);
            (self.fixture_bindings.borrow_mut()).insert(module.to_owned(), index);
        }
        let indexes = self.fixture_bindings.borrow();
        let Some(Some(index)) = indexes.get(module) else {
            return Step::Open;
        };
        let first = (renamed.iter())
            .filter_map(|(fqn, source, f)| {
                let (at, _) = index.get(fqn)?.iter().find(|(_, bound)| bound != name)?;
                Some((*at, source, f))
            })
            .min_by_key(|(at, ..)| *at);
        match first {
            Some((_, source, f)) => Step::Found((*source).clone(), (*f).clone()),
            None => Step::Next,
        }
    }

    /// The names `decls` binds ([`bindings`]) by the fqn of their object (through re-exports and
    /// module aliases, [`ProjectDecls::object_named`]), with their
    /// place in [`bindings`] order. Each name is a step of a budget proportional to the module,
    /// past which `None`: every renamed fixture of the module is open.
    fn bindings_by_target(&self, decls: &ModuleDecls) -> Option<BindingIndex> {
        let budget = self.fixture_budget("fixture bindings");
        let mut index = BindingIndex::default();
        for (at, (bound, target)) in bindings(decls).enumerate() {
            if !budget.take(1) {
                return None;
            }
            let entries = index
                .entry(self.project.object_named(target, super::Asker::Production))
                .or_default();
            entries.push((at, bound.clone()));
        }
        Some(index)
    }

    /// What a module-level name bound to `target` registers ([`Bound`]).
    fn bound_fixture(&self, target: &str) -> Bound {
        let target = self.project.object_named(target, super::Asker::Production);
        let Some((source, source_decls)) = self.project_module_of(&target) else {
            return Bound::Unknown;
        };
        let Some(qualname) = target[source.len()..].strip_prefix('.') else {
            return Bound::Nothing;
        };
        let fixture = (source_decls.pytest.as_ref()).and_then(|d| d.defined_by(qualname));
        match fixture {
            Some(f) => Bound::Fixture(source.to_owned(), f.clone()),
            None if source_decls.functions.contains_key(qualname)
                || source_decls.classes.contains_key(qualname) =>
            {
                Bound::Nothing
            }
            None => Bound::Unknown,
        }
    }

    /// The project module `fqn` is or lies in (the longest such prefix), with its declarations.
    fn project_module_of<'n>(&self, fqn: &'n str) -> Option<(&'n str, &ModuleDecls)> {
        let module = module_prefix(fqn, |m| self.project.module(m).is_some())?;
        Some((module, self.project.module(module)?))
    }

    /// A budget of steps proportional to the module's body, for the lookups of `owner`.
    fn fixture_budget(&self, owner: &'static str) -> Budget {
        Budget::of_function(owner, self.ir.function(self.ir.module_fn))
    }

    /// What a test requesting `fixture` of `module` receives: what calling it gives by the
    /// declarations, for a generator fixture what it yields.
    fn fixture_ty(&self, module: &str, fixture: &Fixture) -> Option<Ty> {
        if fixture.is_async {
            return None;
        }
        let decl = self
            .project
            .module(module)?
            .functions
            .get(&fixture.function)?;
        let returned = decl.declared_return(self.project, self.asker())?;
        if !fixture.yields {
            return Some(returned).filter(|t| !matches!(t, Ty::Coroutine(_)));
        }
        let iterator = returned
            .obj()
            .filter(|o| ITERATORS.contains(&o.class.as_str()))?;
        iterator.args.item().ty()
    }
}
