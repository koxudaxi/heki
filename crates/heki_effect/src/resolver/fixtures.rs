//! The fixture pytest binds to a parameter of a test or a fixture it calls: the parameter reads
//! as if annotated with what calling the fixture gives (assumption R8). The module facts come
//! from the declarations pass ([`PytestDecls`]); [`TypeCtx::fixture_param`] is the one lookup,
//! which only the Advisory lane's parameter seeding reads.

use super::{ModuleDecls, ProjectDecls, TypeCtx, module_prefix, note, split_top_level};
use crate::ModuleInput;
use crate::types::{Elem, Ty};
use heki_ir::walk::Budget;
use heki_ir::{BuiltinKind, ConstLiteral, FunctionKind, InstKind, IrFunction, VarId};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

/// What pytest reads of one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestDecls {
    /// The fixtures at module level and in class bodies, by the name tests request them by,
    /// after their class's qualname for one in a class body (`TestGroup.db`): the last
    /// definition of each, which the module or class holds ([`Fixture::key`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixtures: BTreeMap<String, Fixture>,
    /// The names the parametrize marks of the module's body and class bodies name (decorators
    /// and `pytestmark`), [`ANY_NAME`] for argnames that are no literals.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub parametrized: BTreeSet<String>,
    /// The module or one of its classes defines `pytest_generate_tests`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generates_tests: bool,
    /// Its `pytest_plugins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Plugins>,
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
    /// `name=` gave it another name than the function's: an import binds it by that name only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renamed: bool,
    /// A generator fixture: the test receives what it yields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yields: bool,
    /// An `async def`: only a plugin heki does not read runs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_async: bool,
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
    pub(super) fn of(input: &ModuleInput<'_>, decls: &ModuleDecls) -> Option<Self> {
        let mut out = Self {
            generates_tests: (decls.functions.keys())
                .any(|q| q == GENERATE_TESTS || q.ends_with(".pytest_generate_tests")),
            ..Self::default()
        };
        for f in &input.ir.functions {
            if f.is_module_body || f.is_class_body {
                out.read_body(f);
            } else if let Some(fixture) = fixture_of(f, decls) {
                out.fixtures.insert(fixture.key(), fixture);
            }
        }
        let empty = out.fixtures.is_empty()
            && out.parametrized.is_empty()
            && !out.generates_tests
            && out.plugins.is_none();
        (!empty).then_some(out)
    }

    /// The names the project index lists the module under ([`ProjectDecls::pytest_modules`]).
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        (self.fixtures.values().map(|f| f.name.as_str()))
            .chain(self.parametrized.iter().map(String::as_str))
            .chain(self.generates_tests.then_some(GENERATE_TESTS))
    }

    /// The parametrize calls and the `pytest_plugins` of a module or class body.
    fn read_body(&mut self, body: &IrFunction) {
        let defs: FxHashMap<VarId, &InstKind> = (body.blocks.iter())
            .flat_map(|b| &b.insts)
            .filter_map(|i| Some((i.kind.dst()?, &i.kind)))
            .collect();
        for i in body.blocks.iter().flat_map(|b| &b.insts) {
            match &i.kind {
                InstKind::MethodCall {
                    method,
                    args,
                    kwargs,
                    ..
                } if method == "parametrize" => self.parametrize(&defs, args, kwargs),
                InstKind::Call {
                    callee,
                    callee_var,
                    args,
                    kwargs,
                    ..
                } if callee.rsplit('.').next() == Some("parametrize")
                    || callee_var.and_then(|v| defs.get(&v)).is_some_and(
                        |d| matches!(d, InstKind::AttrLoad { attr, .. } if attr == "parametrize"),
                    ) =>
                {
                    self.parametrize(&defs, args, kwargs);
                }
                InstKind::StoreGlobal { name, value }
                    if body.is_module_body && name == "pytest_plugins" =>
                {
                    let named = strings(&defs, *value);
                    self.plugins = Some(match (self.plugins.take(), named) {
                        (None, Some(names)) => Plugins::Named(names.into()),
                        (Some(Plugins::Named(before)), Some(names)) => {
                            Plugins::Named(before.iter().cloned().chain(names).collect())
                        }
                        _ => Plugins::Unknown,
                    });
                }
                _ => {}
            }
        }
    }

    /// The names `parametrize(argnames, ...)` gives values: a comma-separated string or a list
    /// or tuple of strings, positional or `argnames=`.
    fn parametrize(
        &mut self,
        defs: &FxHashMap<VarId, &InstKind>,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
    ) {
        let argnames = (kwargs.iter())
            .find(|(k, _)| k.as_deref() == Some("argnames"))
            .map(|(_, v)| *v)
            .or_else(|| args.first().copied());
        match argnames.and_then(|v| strings(defs, v)) {
            Some(names) => self.parametrized.extend(
                (names.iter().flat_map(|n| n.split(',')))
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned),
            ),
            None => {
                self.parametrized.insert(ANY_NAME.to_owned());
            }
        }
    }
}

/// The string literals `var` is: one, or the items of a list or tuple display of them.
fn strings(defs: &FxHashMap<VarId, &InstKind>, var: VarId) -> Option<Vec<String>> {
    let literal = |v: &VarId| match defs.get(v) {
        Some(InstKind::Const {
            literal: ConstLiteral::Str(s),
            ..
        }) => Some(s.clone()),
        _ => None,
    };
    match defs.get(&var)? {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Tuple,
            elems,
            ..
        } => elems.iter().map(literal).collect(),
        _ => literal(&var).map(|s| vec![s]),
    }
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
    let renamed = decorator.split_once('(').and_then(|(_, args)| {
        let args = args.trim_end().strip_suffix(')').unwrap_or(args);
        split_top_level(args, ',').into_iter().find_map(|arg| {
            let (key, value) = arg.split_once('=')?;
            (key.trim() == "name").then(|| string_literal(value.trim()))?
        })
    });
    Some(Fixture {
        name: renamed.clone().unwrap_or_else(|| f.name.clone()),
        function: f.qualname.clone(),
        owner: f.owner_class_qualname.clone(),
        renamed: renamed.is_some_and(|name| name != f.name),
        yields: matches!(
            f.kind,
            FunctionKind::Generator | FunctionKind::AsyncGenerator
        ),
        is_async: matches!(f.kind, FunctionKind::Async | FunctionKind::AsyncGenerator),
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
        .is_some_and(|s| s.starts_with("pytest.mark.") || s.starts_with("_pytest.mark."))
}

/// The text of a plain one-line string literal (`"db"`, `'db'`).
fn string_literal(text: &str) -> Option<String> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains(['\\', quote])).then(|| inner.to_owned())
}

/// Who requests a fixture by a parameter, and so where pytest's lookup starts.
struct Requester<'f> {
    module: &'f str,
    /// The class of a test method or of a fixture defined in a class body, by qualname.
    class: Option<&'f str>,
    /// A fixture requesting the name it defines gets the one it overrides: the lookup starts
    /// past the fixture's own place.
    overriding: Option<&'f Fixture>,
}

/// What one place of the lookup gives for a name.
enum Step {
    /// The fixture of the module named first.
    Found(String, Fixture),
    /// The name is bound to something heki cannot tell is no fixture: the lookup stops.
    Open,
    /// Nothing of that name here.
    Next,
}

impl ProjectDecls {
    /// The modules whose pytest declarations mention `name` (a fixture of that name, a
    /// parametrize naming it; [`ANY_NAME`], [`GENERATE_TESTS`]).
    fn pytest_modules(&self, name: &str) -> &[String] {
        self.read(|k| note(&mut k.pytest_names, name));
        self.pytest_modules.get(name).map_or(&[], Vec::as_slice)
    }
}

impl TypeCtx<'_> {
    /// The type of parameter `i` of `f` as pytest binds it to a fixture, when `f` is a test
    /// default discovery collects or a fixture, and the parameter has no annotation and no
    /// default. A test's parameter gets the fixture the lookup from the test finds (its class
    /// and their bases, its module, the `conftest.py` of each directory up to the project root,
    /// the project modules `pytest_plugins` names, then the catalog). A fixture's parameter is
    /// looked up from each test requesting it, where another fixture of the name may be the
    /// nearest: the lookup from the fixture's own place, joined with every other fixture of
    /// the project with that name.
    pub(crate) fn fixture_param(&self, f: &IrFunction, i: usize) -> Option<Ty> {
        let p = &f.params[i];
        if p.has_default || p.is_vararg || p.is_kwarg || p.annotation.is_some() {
            return None;
        }
        if !self.kb.pytest_discovery_known() {
            return None;
        }
        let pytest = self.module.pytest.as_deref();
        let own = fixture_of(f, self.module)
            .and_then(|fixture| pytest?.fixtures.get(&fixture.key()))
            .filter(|fixture| fixture.function == f.qualname);
        let name = p.name.as_str();
        let requester = match own {
            Some(fixture) => {
                let marks_only = (f.decorators.iter())
                    .all(|d| is_fixture_decorator(d, self.module) || is_mark(d, self.module));
                if fixture.is_async || !marks_only || self.any_test_may_parametrize(name) {
                    return None;
                }
                Requester {
                    module: self.module_name(),
                    class: fixture.owner.as_deref(),
                    overriding: (fixture.name == name).then_some(fixture),
                }
            }
            None => {
                let requester = self.collected_test(f)?;
                let parametrized = pytest.is_some_and(|d| {
                    d.parametrized.contains(name) || d.parametrized.contains(ANY_NAME)
                });
                if parametrized || self.generates_tests_for(requester.module) {
                    return None;
                }
                requester
            }
        };
        let nearest = self.fixture_lookup(name, &requester)?;
        if own.is_none() {
            return Some(nearest);
        }
        // Any other fixture of the name may be the one a test requesting this fixture sees.
        match self.fixtures_named(name)? {
            Some(others) => nearest.join(&others),
            None => Some(nearest),
        }
    }

    /// The join of the types of every project fixture named `name` (the fixture asking among
    /// them, which only widens it; `Some(None)` when there is none), once per module. Each fixture visited is a step of a budget
    /// proportional to the module: fixtures of one name in many modules that all request it
    /// would otherwise make every module join all of them.
    fn fixtures_named(&self, name: &str) -> Option<Option<Ty>> {
        if let Some(joined) = self.fixture_joins.borrow().get(name) {
            return joined.clone();
        }
        let body = self.ir.functions.iter().find(|f| f.is_module_body);
        let budget = body.map(|b| Budget::of_function("fixture joins", b));
        let joined = (|| {
            let mut joined: Option<Ty> = None;
            for module in self.project.pytest_modules(name) {
                let decls = self.project.module(module)?;
                let fixtures = decls.pytest.iter().flat_map(|d| d.fixtures.values());
                for other in fixtures.filter(|x| x.name == name) {
                    if !budget.as_ref()?.take(1) {
                        return None;
                    }
                    let ty = self.fixture_ty(module, other)?;
                    joined = Some(match joined {
                        Some(before) => before.join(&ty)?,
                        None => ty,
                    });
                }
            }
            Some(joined)
        })();
        (self.fixture_joins.borrow_mut()).insert(name.to_owned(), joined.clone());
        joined
    }

    /// Where the lookup of the test `f` starts, when pytest's default discovery collects it: a
    /// plain `def test*` at module level of a `test_*.py` or `*_test.py` module, or a method
    /// `test*` of a class `Test*` that has no `__init__` or `__new__` and derives from project
    /// classes only (pytest passes no fixtures to a `unittest.TestCase`). Every decorator is one
    /// of pytest's marks.
    fn collected_test<'f>(&'f self, f: &'f IrFunction) -> Option<Requester<'f>> {
        let module = self.module_name();
        let stem = module.rsplit('.').next().unwrap_or(module);
        let collected_file =
            !self.module.is_package && (stem.starts_with("test_") || stem.ends_with("_test"));
        let marks_only = f.decorators.iter().all(|d| is_mark(d, self.module));
        if !collected_file
            || !marks_only
            || f.kind != FunctionKind::Sync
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
            let fqn = format!("{module}.{class}");
            let test_class = class.split('.').all(|part| part.starts_with("Test"));
            let constructed = ["__init__", "__new__"]
                .iter()
                .any(|m| self.project.mro_method(&fqn, m).is_some());
            let outside = (self.project.mro_of(&fqn).iter())
                .any(|c| c != "builtins.object" && !self.project.is_project_class(c));
            if !test_class || constructed || outside {
                return None;
            }
        }
        Some(Requester {
            module,
            class,
            overriding: None,
        })
    }

    /// `pytest_generate_tests` in the module or a `conftest.py` above it may parametrize any
    /// parameter of its tests.
    fn generates_tests_for(&self, module: &str) -> bool {
        let generates = |m: &ModuleDecls| m.pytest.as_ref().is_some_and(|d| d.generates_tests);
        generates(self.module)
            || (self.conftests(module).iter())
                .any(|c| self.project.module(c).is_some_and(generates))
    }

    /// A test anywhere may parametrize the name a fixture requests, which then replaces the
    /// fixture of that name for the test and for every fixture it requests.
    fn any_test_may_parametrize(&self, name: &str) -> bool {
        let names = |m: &String| {
            (self.project.module(m)?.pytest.as_deref())
                .map(|d| d.parametrized.contains(name) || d.parametrized.contains(ANY_NAME))
        };
        (self.project.pytest_modules(name).iter()).any(|m| names(m) == Some(true))
            || !self.project.pytest_modules(ANY_NAME).is_empty()
            || !self.project.pytest_modules(GENERATE_TESTS).is_empty()
    }

    /// The `conftest.py` modules of the directories holding `module`, nearest first
    /// (`a.b.conftest`, `a.conftest`, `conftest`): heki names a module by its path.
    fn conftests(&self, module: &str) -> Vec<String> {
        let decls = self.project.module(module);
        let parts: Vec<&str> = module.split('.').collect();
        let package = if decls.is_some_and(|d| d.is_package) {
            &parts[..]
        } else {
            &parts[..parts.len() - 1]
        };
        (0..=package.len())
            .rev()
            .map(|n| match n {
                0 => "conftest".to_owned(),
                n => format!("{}.conftest", package[..n].join(".")),
            })
            .filter(|c| c != module)
            .collect()
    }

    /// The type of the fixture `name` the lookup from `requester` finds.
    fn fixture_lookup(&self, name: &str, requester: &Requester<'_>) -> Option<Ty> {
        let skip = requester.overriding;
        let mut plugins: Vec<String> = Vec::new();
        let mut plugins_open = false;
        let mut note_plugins =
            |m: &ModuleDecls| match m.pytest.as_ref().and_then(|d| d.plugins.as_ref()) {
                Some(Plugins::Named(named)) => plugins.extend(named.iter().cloned()),
                Some(Plugins::Unknown) => plugins_open = true,
                None => {}
            };
        let classes = match requester.class {
            Some(class) if skip.is_none() => self
                .project
                .mro_of(&format!("{}.{class}", requester.module)),
            _ => Vec::new(),
        };
        for class in classes.iter().filter(|c| self.project.is_project_class(c)) {
            let module = module_prefix(class, |m| self.project.module(m).is_some())?;
            let owner = class[module.len()..].strip_prefix('.')?;
            match self.module_step(module, name, Some(owner)) {
                Step::Found(m, f) => return self.fixture_ty(&m, &f),
                Step::Open => return None,
                Step::Next => {}
            }
        }
        let places =
            std::iter::once(requester.module.to_owned()).chain(self.conftests(requester.module));
        for (n, place) in places.enumerate() {
            let Some(decls) = self.project.module(&place) else {
                continue;
            };
            note_plugins(decls);
            // An overriding fixture defined at module level starts past its module.
            if n == 0 && skip.is_some_and(|f| f.owner.is_none()) {
                continue;
            }
            match self.module_step(&place, name, None) {
                Step::Found(m, f) => return self.fixture_ty(&m, &f),
                Step::Open => return None,
                Step::Next => {}
            }
        }
        if plugins_open {
            return None;
        }
        for plugin in &plugins {
            match self.module_step(plugin, name, None) {
                Step::Found(m, f) => return self.fixture_ty(&m, &f),
                Step::Open => return None,
                Step::Next => {}
            }
        }
        self.kb.fixture_class(name).map(Ty::inst)
    }

    /// What `module` gives for the fixture `name`: in the body of its class `owner`, or at
    /// module level, where an import may bind a fixture of another module.
    fn module_step(&self, module: &str, name: &str, owner: Option<&str>) -> Step {
        let Some(decls) = self.project.module(module) else {
            return Step::Next;
        };
        let defined = (decls.pytest.as_ref()).and_then(|d| d.fixtures.get(&scope_key(owner, name)));
        if let Some(fixture) = defined {
            return Step::Found(module.to_owned(), fixture.clone());
        }
        if owner.is_some() || decls.functions.contains_key(name) || decls.classes.contains_key(name)
        {
            return Step::Next;
        }
        let Some(target) = decls.imports.get(name) else {
            return if decls.binds(name) {
                Step::Open
            } else {
                Step::Next
            };
        };
        let target = self.project.canonical(target);
        let Some(source) = module_prefix(&target, |m| self.project.module(m).is_some()) else {
            return Step::Open;
        };
        let Some(qualname) = target[source.len()..].strip_prefix('.') else {
            return Step::Next;
        };
        let Some(source_decls) = self.project.module(source) else {
            return Step::Open;
        };
        let imported = (source_decls.pytest.iter().flat_map(|d| d.fixtures.values()))
            .find(|f| f.function == qualname && f.owner.is_none());
        match imported {
            Some(f) if !f.renamed || f.name == name => Step::Found(source.to_owned(), f.clone()),
            Some(_) => Step::Next,
            None if source_decls.functions.contains_key(qualname)
                || source_decls.classes.contains_key(qualname) =>
            {
                Step::Next
            }
            None => Step::Open,
        }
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
        let returned = decl.declared_return(self.project)?;
        if !fixture.yields {
            return Some(returned).filter(|t| !matches!(t, Ty::Coroutine(_)));
        }
        let iterator = returned
            .obj()
            .filter(|o| ITERATORS.contains(&o.class.as_str()))?;
        match iterator.args.item() {
            Elem::Of(t) => Some(t),
            _ => None,
        }
    }
}
