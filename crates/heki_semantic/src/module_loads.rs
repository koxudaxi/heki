//! The places where a module loads others.

use crate::load_hints::Place;
use crate::{
    GuardKind, LazyNames, LoadKind, ModuleIdentity, ModuleImport, RootPackage, SemanticModel,
    StarImport, lazy_string, loaded_module, resolve_relative_module,
};
use heki_ast::raw_ast::visitor::source_order::{self, SourceOrderVisitor};
use heki_ast::raw_ast::{self as ast, Expr, Number, Stmt};
use heki_ast::{ParsedModule, Ranged, Span, TextRange, fstring_known, is_dotted_name};
use heki_env::pytest_plugins::{PLUGINS_GLOBAL, plugin_names};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

/// A place where a module may load others ([`SemanticModel::module_loads`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModuleLoad {
    /// One name of an import statement, a star import, a call, a string, or a list of plugins.
    pub span: Span,
    pub target: LoadTarget,
    /// The guard the place is under: `None` for code that runs when the module does.
    pub guard: Option<GuardKind>,
}

/// What a [`ModuleLoad`] names, relative names made absolute. Python loads every package above a
/// module before it: `a` and `a.b` for `a.b.c`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LoadTarget {
    /// `import a.b`, `import_module("a.b")`, an entry of `pytest_plugins`: the module.
    Module(String),
    /// `from a import b`: the module `a`, and the module `a.b` where `b` is one.
    From { module: String, name: String },
    /// `from a import *`: the module `a`, and those below it that its `__all__` names. The
    /// `pytest_plugins` of `a`, which this takes over, are among the loads of `a`.
    Star(String),
    /// `import_module(f"plugins.{name}")`: the modules whose name starts with this text.
    Under(String),
    /// A string that spells a dotted name, which loads nothing by itself and may be no module's
    /// (`"data.txt"`): `"shop.urls"` or `f"{__package__}.urls"` of a setting, `app.cli` of
    /// `"app.cli:main"`.
    Spelled(String),
    /// A load by a name the source does not say: any module.
    Open,
}

/// One name of an import statement, or a star import.
#[derive(Debug, Clone, Copy)]
pub enum ImportStatement<'m> {
    Import(&'m ModuleImport),
    Star(&'m StarImport),
}

impl<'m> ImportStatement<'m> {
    pub fn span(self) -> Span {
        match self {
            Self::Import(import) => import.span,
            Self::Star(star) => star.span,
        }
    }

    pub fn in_type_checking(self) -> bool {
        match self {
            Self::Import(import) => import.in_type_checking,
            Self::Star(star) => star.in_type_checking,
        }
    }

    /// The level and the module it names, as written: `a.b` of `import a.b`, and `a` with level 1
    /// of `from .a import b`.
    pub fn module(self) -> (u32, Option<&'m str>) {
        match self {
            Self::Import(import) if !import.is_from => (0, Some(&import.imported_name)),
            Self::Import(import) => (import.level, import.module.as_deref()),
            Self::Star(star) => (star.level, star.module.as_deref()),
        }
    }
}

/// The functions that load a module by its name.
pub(crate) const IMPORTERS: [&str; 2] = ["import_module", "__import__"];

impl SemanticModel {
    /// The import statements of the module, the star imports after the others.
    pub fn import_statements(&self) -> impl Iterator<Item = ImportStatement<'_>> {
        let imports = self.imports.iter().map(ImportStatement::Import);
        imports.chain(self.star_imports.iter().map(ImportStatement::Star))
    }

    /// Every place where `module`, the module the model was built from, may load others, by
    /// position: import statements anywhere in it, calls of `import_module` and `__import__`, the
    /// entries of `pytest_plugins`, and strings that spell a dotted name. `identity` is the
    /// module's place in the project. Computed by a walk over the module, which takes more stack
    /// the deeper the code is nested, as [`crate::analyze_module`] does.
    ///
    /// A load is listed too often rather than missed: it may not run, and its module may not
    /// exist. Every other use of these names, whoever defines them, is [`LoadTarget::Open`]
    /// (`map(import_module, names)`, `pytest_plugins.append(name)`,
    /// `from .settings import ACTIVE as pytest_plugins`).
    ///
    /// Not listed is what loads by a path or a loader (`spec_from_file_location`, `runpy`,
    /// `exec`), by an entry point, or in a function of another module, nor what changes the
    /// modules that names find (`sys.path`, `sys.modules`, `__path__`), nor a `pytest_plugins`
    /// that only a string names (`globals()["pytest_plugins"]`, `setattr`).
    pub fn module_loads(
        &self,
        module: &ParsedModule,
        identity: ModuleIdentity<'_>,
    ) -> Vec<ModuleLoad> {
        let renamed = (self.imports.iter())
            .filter(|import| IMPORTERS.contains(&&*import.imported_name))
            .map(|import| &*import.bound_name);
        let mut loads = Loads {
            model: self,
            // Whose binding a use reads is not looked up: one of a function hides the module's.
            names: LazyNames::of(Some(identity), !self.star_imports.is_empty(), |name| {
                let mut bindings = self.scopes.iter().flat_map(|scope| &scope.bindings);
                bindings.any(|binding| binding.name == name)
            }),
            loaders: IMPORTERS.into_iter().chain(renamed).collect(),
            plugins: FxHashSet::default(),
            found: Vec::new(),
        };
        let (current, is_package) = (identity.name, identity.is_package);
        let root = identity.root_is_package.then(RootPackage::default);
        for statement in self.import_statements() {
            let (level, name) = statement.module();
            // Python refuses a relative import that climbs past its top-level package.
            let Some(module) = loaded_module(current, is_package, level, name, root.as_ref())
            else {
                continue;
            };
            let target = match statement {
                ImportStatement::Import(import) if import.is_from => LoadTarget::From {
                    module,
                    name: import.imported_name.clone(),
                },
                ImportStatement::Import(_) => LoadTarget::Module(module),
                ImportStatement::Star(_) => LoadTarget::Star(module),
            };
            loads.add(statement.span(), target);
        }
        self.visit_places(module, |place| loads.read(place));
        let mut named = PluginsNamed(Vec::new());
        named.visit_body(module.suite());
        named.0.retain(|place| !loads.plugins.contains(place));
        (named.0.into_iter()).for_each(|unread| loads.add(unread, LoadTarget::Open));
        loads.found.sort();
        loads.found.dedup();
        loads.found
    }
}

/// Collects [`SemanticModel::module_loads`].
struct Loads<'m> {
    model: &'m SemanticModel,
    names: LazyNames,
    /// [`IMPORTERS`], and the names that imports of them bind.
    loaders: FxHashSet<&'m str>,
    /// Where an assignment that was read has the name [`PLUGINS_GLOBAL`].
    plugins: FxHashSet<TextRange>,
    found: Vec<ModuleLoad>,
}

impl Loads<'_> {
    fn add(&mut self, span: impl Into<Span>, target: LoadTarget) {
        let span = span.into();
        let guard = [GuardKind::TypeChecking, GuardKind::MainGuard]
            .into_iter()
            .find(|kind| self.model.in_guard(*kind, span.start));
        self.found.push(ModuleLoad {
            span,
            target,
            guard,
        });
    }

    fn read(&mut self, place: Place<'_>) {
        match place {
            Place::Call(loader) if loader.kind == LoadKind::Import => {
                let mut arguments = loader.call.arguments.iter_source_order();
                // What an unpacking passes to `__import__` may be a `fromlist` or a `level`.
                let unpacks = arguments.any(|argument| argument.is_variadic());
                let named = ByName::of(loader.function, loader.call)
                    .filter(|call| call.anchored || !unpacks);
                let target = named.and_then(|call| self.named(&call));
                self.add(loader.call.range(), target.unwrap_or(LoadTarget::Open));
            }
            Place::Call(_) => {}
            Place::Statement(stmt) => {
                if let Some((name, value)) = plugins(stmt) {
                    self.plugins.insert(name);
                    value.into_iter().for_each(|value| self.read_plugins(value));
                }
            }
            Place::Expr(expr) => {
                if let Some(target) = self.told_by(expr) {
                    self.add(expr.range(), target);
                }
            }
        }
    }

    /// Add the plugins that `value`, assigned to [`PLUGINS_GLOBAL`], names.
    fn read_plugins(&mut self, value: &Expr) {
        let entries = display(value);
        for entry in entries.unwrap_or(std::slice::from_ref(value)) {
            let (text, whole) = self.known_text(entry);
            match entries {
                _ if !whole => self.add(entry.range(), LoadTarget::Open),
                Some(_) => self.add(entry.range(), LoadTarget::Module(text)),
                None => plugin_names(&text)
                    .for_each(|name| self.add(entry.range(), LoadTarget::Module(name.to_owned()))),
            }
        }
    }

    fn named(&self, call: &ByName<'_>) -> Option<LoadTarget> {
        let (text, whole) = self.known_text(call.name);
        let package = call.package.map(|package| self.known_text(package));
        let package = package.and_then(|(name, whole)| whole.then_some(name));
        let module = absolute_module_name(&text, package.as_deref(), !whole)?;
        Some(match module.is_empty() {
            true => LoadTarget::Open,
            false if whole && !call.takes_names => LoadTarget::Module(module),
            false => LoadTarget::Under(module),
        })
    }

    /// The text of `expr` before the first part the module cannot know when it is imported, and
    /// whether that is all of it.
    fn known_text(&self, expr: &Expr) -> (String, bool) {
        let known = |part: &Expr| lazy_string(part, &self.names);
        let mut text = String::new();
        let mut parts = vec![expr];
        while let Some(part) = parts.pop() {
            let (part, whole) = match part {
                Expr::BinOp(sum) if sum.op == ast::Operator::Add => {
                    parts.extend([&*sum.right, &*sum.left]);
                    continue;
                }
                Expr::FString(_) => fstring_known(part, known).unwrap_or_default(),
                _ => known(part).map_or_else(Default::default, |text| (text, true)),
            };
            text.push_str(&part);
            if !whole {
                return (text, false);
            }
        }
        (text, true)
    }

    fn told_by(&self, expr: &Expr) -> Option<LoadTarget> {
        match expr {
            Expr::StringLiteral(_) | Expr::FString(_) => {
                // Not what an f-string in the f-string says, so that each is read once.
                let known = |field: &Expr| match field {
                    Expr::Name(_) | Expr::Attribute(_) => lazy_string(field, &self.names),
                    _ => None,
                };
                let (text, whole) = match expr {
                    Expr::StringLiteral(string) => (string.value.to_str().to_owned(), true),
                    _ => fstring_known(expr, known)?,
                };
                let name = text.split(':').next().filter(|_| whole)?;
                let below = name.trim_start_matches('.');
                let is_dotted = below.len() < name.len() || below.contains('.');
                let named = (is_dotted && is_dotted_name(below))
                    .then(|| absolute_module_name(name, self.names.package.as_deref(), false))?;
                named.map(LoadTarget::Spelled)
            }
            Expr::Name(name) if name.ctx.is_load() => {
                (self.loaders.contains(name.id.as_str())).then_some(LoadTarget::Open)
            }
            Expr::Attribute(attribute) if attribute.ctx.is_load() => {
                (IMPORTERS.contains(&attribute.attr.as_str())).then_some(LoadTarget::Open)
            }
            _ => None,
        }
    }
}

/// Where `stmt` has the name [`PLUGINS_GLOBAL`] and what it assigns to it or adds to its list.
/// `None` for every statement that makes the plugins in another way: a second target (`names =
/// pytest_plugins = []`) is another name of the list, and `+= "_db"` changes the last name of a
/// string.
fn plugins(stmt: &Stmt) -> Option<(TextRange, Option<&Expr>)> {
    let (target, value) = match stmt {
        Stmt::Assign(assign) => match &*assign.targets {
            [target] => (target, Some(&*assign.value)),
            _ => return None,
        },
        Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()),
        Stmt::AugAssign(assign)
            if assign.op == ast::Operator::Add && display(&assign.value).is_some() =>
        {
            (&*assign.target, Some(&*assign.value))
        }
        _ => return None,
    };
    matches!(target, Expr::Name(n) if n.id == PLUGINS_GLOBAL).then(|| (target.range(), value))
}

/// The entries of a list or a tuple that is written out.
fn display(expr: &Expr) -> Option<&[Expr]> {
    match expr {
        Expr::List(list) => Some(&list.elts),
        Expr::Tuple(tuple) => Some(&tuple.elts),
        _ => None,
    }
}

/// Every place that has the name [`PLUGINS_GLOBAL`], whatever it does there, but a `global`
/// declaration and the module of a `from` import.
struct PluginsNamed(Vec<TextRange>);

impl<'a> SourceOrderVisitor<'a> for PluginsNamed {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Global(_) | Stmt::Nonlocal(_) => {}
            Stmt::ImportFrom(import) => import.names.iter().for_each(|a| self.visit_alias(a)),
            _ => source_order::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::Name(name) if name.id == PLUGINS_GLOBAL) {
            self.0.push(expr.range());
        }
        source_order::walk_expr(self, expr);
    }

    fn visit_identifier(&mut self, identifier: &'a ast::Identifier) {
        if identifier.id == PLUGINS_GLOBAL {
            self.0.push(identifier.range());
        }
    }
}

impl LazyNames {
    /// The names of the module `identity`, which `bound` tells the module globals of; none
    /// without an `identity`.
    pub(crate) fn of(
        identity: Option<ModuleIdentity<'_>>,
        star_import: bool,
        bound: impl Fn(&str) -> bool,
    ) -> Self {
        // A project whose root is a package names its modules without it, so no real package
        // name is known there.
        let known = identity.filter(|i| !i.root_is_package);
        let package = known.map(|i| match (i.is_package, i.name.rsplit_once('.')) {
            (true, _) => i.name.to_owned(),
            (false, Some((parent, _))) => parent.to_owned(),
            (false, None) => String::new(),
        });
        Self {
            package: package.filter(|_| !bound("__package__") && !bound("__spec__")),
            // `python -m pkg.mod` and a `__main__` module run under the name `__main__`.
            name: (known.filter(|i| i.name.rsplit('.').next() != Some("__main__")))
                .map(|i| i.name.to_owned())
                .filter(|_| !bound("__name__")),
            builtins: !star_import && !["frozenset", "set", "tuple", "list"].into_iter().any(bound),
        }
    }
}

/// The arguments of a call that loads a module by its name.
pub(crate) struct ByName<'a> {
    pub(crate) name: &'a Expr,
    /// The package a relative name is anchored at.
    pub(crate) package: Option<&'a Expr>,
    /// A call of `import_module`, whose relative names have an anchor.
    anchored: bool,
    /// `__import__("a", fromlist=["b"])` loads the module `a.b` too, where there is one.
    takes_names: bool,
}

impl<'a> ByName<'a> {
    /// `None` for a call of `function` that passes no name, or a `level` that may anchor the name
    /// at the calling module.
    pub(crate) fn of(function: &str, call: &'a ast::ExprCall) -> Option<Self> {
        let argument = |name, position| call.arguments.find_argument_value(name, position);
        let is_zero = |expr: &Expr| matches!(expr, Expr::NumberLiteral(n) if matches!(&n.value, Number::Int(i) if *i == 0u8));
        let anchored = function.ends_with("import_module");
        (anchored || argument("level", 4).is_none_or(is_zero)).then_some(Self {
            name: argument("name", 0)?,
            package: argument("package", 1).filter(|_| anchored),
            anchored,
            takes_names: !anchored && argument("fromlist", 3).is_some(),
        })
    }
}

/// The absolute name of the module that `name`, passed to `importlib.import_module` with
/// `package`, names, or with `head`, the text that name starts with (`pkg.parser.` of
/// `f"pkg.parser.{name}"`). A name starting with a dot is anchored at `package`, one package up for
/// each further dot (`import_module("..base", "pkg.parser")` imports `pkg.base`). `None` when a
/// relative name has no package or climbs past its top-level package, where `importlib` raises,
/// and for a head of dots only: more dots may follow, climbing further.
pub fn absolute_module_name(name: &str, package: Option<&str>, head: bool) -> Option<String> {
    let rest = name.trim_start_matches('.');
    let level = name.len() - rest.len();
    if level == 0 {
        return Some(name.to_owned());
    }
    if head && rest.is_empty() {
        return None;
    }
    let package = package.filter(|p| !p.is_empty())?;
    resolve_relative_module(
        package,
        true,
        u32::try_from(level).ok()?,
        Some(rest).filter(|r| !r.is_empty()),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module_as;
    use heki_ast::parse_module;
    use heki_env::PythonVersion;

    fn loads_in(source: &str, identity: ModuleIdentity<'_>) -> Vec<ModuleLoad> {
        let module = parse_module(source).unwrap();
        let profile = PythonVersion::PY315.into();
        let model = analyze_module_as(&module, source, profile, Some(identity));
        model.module_loads(&module, identity)
    }

    /// The loads of a source that is the module `app.web.views`, each as a short text.
    fn loads(source: &str) -> Vec<String> {
        loads_as(source, "app.web.views", false)
    }

    fn loads_as(source: &str, name: &str, is_package: bool) -> Vec<String> {
        let identity = ModuleIdentity {
            name,
            is_package,
            root_is_package: false,
        };
        (loads_in(source, identity).into_iter())
            .map(|load| {
                let target = match load.target {
                    LoadTarget::Module(module) => module,
                    LoadTarget::From { module, name } => format!("{module}:{name}"),
                    LoadTarget::Star(module) => format!("{module}:*"),
                    LoadTarget::Under(head) => format!("{head}..."),
                    LoadTarget::Spelled(name) => format!("{name:?}"),
                    LoadTarget::Open => "?".to_owned(),
                };
                match load.guard {
                    None => target,
                    Some(guard) => format!("{target} {guard:?}"),
                }
            })
            .collect()
    }

    #[test]
    fn import_statements_wherever_they_are() {
        let source = "\
import a.b, c as d
from e.f import g, h as i
from j import *
from . import k
from .l import m
from .. import n
from ...o import p
from ....q import r
from .s import *
def f():
    import t
    class C:
        try: from u import v
        except ImportError: lazy = 1
";
        let mut expected = vec!["a.b", "c", "e.f:g", "e.f:h", "j:*"];
        expected.extend(["app.web:k", "app.web.l:m", "app:n"]);
        expected.extend(["app.web.s:*", "t", "u:v"]);
        assert_eq!(loads(source), expected);
    }

    #[test]
    fn relative_imports_start_at_the_package() {
        let source = "from . import a\nfrom .b import c\nfrom .. import d\n";
        let of = |name, is_package| loads_as(source, name, is_package);
        assert_eq!(of("app.web", true), ["app.web:a", "app.web.b:c", "app:d"]);
        assert_eq!(of("app", true), ["app:a", "app.b:c"]);
        assert!(of("app", false).is_empty());
        // The modules of a root that is a package are named without it.
        let identity = ModuleIdentity {
            name: "views",
            is_package: false,
            root_is_package: true,
        };
        let found = loads_in(source, identity);
        let targets: Vec<LoadTarget> = found.into_iter().map(|load| load.target).collect();
        let from = |module: &str, name: &str| LoadTarget::From {
            module: module.to_owned(),
            name: name.to_owned(),
        };
        assert_eq!(targets, [from("", "a"), from("b", "c")]);
    }

    #[test]
    fn modules_loaded_by_name() {
        for (call, expected) in [
            ("importlib.import_module(\"a.b\")", vec!["a.b"]),
            ("load(name=\"a\")", vec!["a"]),
            ("load(\".a\", \"b.c\")", vec!["b.c.a"]),
            ("load(\"..a\", package=__package__)", vec!["app.a"]),
            ("load(\".a\", __spec__.parent)", vec!["app.web.a"]),
            ("load(\".a\", __name__)", vec!["app.web.views.a"]),
            ("load(f\"{__package__}.a\" \".b\")", vec!["app.web.a.b"]),
            ("load(__name__ + \".a\")", vec!["app.web.views.a"]),
            ("load(f\"a.{name}\")", vec!["a...."]),
            ("load(\"a.\" + name)", vec!["a...."]),
            ("load(f\".a{name}\", __package__)", vec!["app.web.a..."]),
            ("load(f\"{__package__}.{name}\")", vec!["app.web...."]),
            ("load(name), load(), load(\"\")", vec!["?", "?", "?"]),
            (
                "load(f\"{name}.a\"), load(f\"{__name__!r}\")",
                vec!["?", "?"],
            ),
            ("load(f\".{name}\", __package__)", vec!["?"]),
            ("load(\".a\"), load(\".a\", package)", vec!["?", "?"]),
            ("load(\"....a\", __package__)", vec!["?"]),
            ("__import__(\"a.b\")", vec!["a.b"]),
            ("__import__(\"a\", fromlist=[\"b\"])", vec!["a..."]),
            ("__import__(\"a\", level=1)", vec!["?"]),
            ("__import__(\"a\", *rest)", vec!["?"]),
            (
                "__import__(\"a\", **rest), load(\"a\", **rest)",
                vec!["?", "a"],
            ),
            // Whatever another object does under the name, and what is called later.
            ("self.import_module(\"a\")", vec!["?"]),
            ("map(load, names)", vec!["?"]),
            ("again = importlib.import_module", vec!["?"]),
            ("importlib.import_module = again", vec![]),
            ("load = again", vec![]),
            ("data.load(names)", vec![]),
        ] {
            let source =
                format!("import importlib\nfrom importlib import import_module as load\n{call}\n");
            let mut found = loads(&source);
            found.retain(|load| !load.starts_with('"'));
            assert_eq!(found[..2], ["importlib", "importlib:import_module"]);
            assert_eq!(found[2..], expected, "{call}");
        }
    }

    /// The names of the module are no longer its own once the module binds them.
    #[test]
    fn a_module_that_binds_its_name() {
        let load = "__import__(__name__)\n";
        for (before, expected) in [
            ("", "app.web.views"),
            ("__name__ = b\n", "?"),
            ("def f():\n    __name__ = b\n", "?"),
            ("def f(__name__): ...\n", "?"),
            ("def f(__package__): ...\n", "app.web.views"),
        ] {
            assert_eq!(loads(&format!("{before}{load}")), [expected], "{before}");
        }
    }

    #[test]
    fn a_function_named_like_an_importer() {
        let source = "\
from .loading import import_module
import_module(\"a.b\")
";
        assert_eq!(
            loads(source),
            ["app.web.loading:import_module", "?", "\"a.b\""]
        );
    }

    #[test]
    fn plugins_a_module_names() {
        for (source, expected) in [
            ("pytest_plugins = [\"a\", \"b\"]", vec!["a", "b"]),
            ("pytest_plugins = \"a,b.c\"", vec!["a", "b.c"]),
            ("pytest_plugins: tuple = (\"a\",)", vec!["a"]),
            ("pytest_plugins: list[str]", vec![]),
            ("if x: pytest_plugins += [\"a\"]", vec!["a"]),
            (
                "pytest_plugins = \"a,\" + f\"{__package__}.b\"",
                vec!["a", "app.web.b", "\"app.web.b\""],
            ),
            // pytest splits no entry of a list.
            ("pytest_plugins = [\"a,b\", f\"c\"]", vec!["a,b", "c"]),
            ("pytest_plugins = (\"a,b\")", vec!["a", "b"]),
            (
                "pytest_plugins = [\"a.b\", *more]",
                vec!["a.b", "\"a.b\"", "?"],
            ),
            ("pytest_plugins = find()", vec!["?"]),
            ("pytest_plugins.append(\"a\")", vec!["?"]),
            ("plugins = [\"a\"]", vec![]),
        ] {
            assert_eq!(loads(source), expected, "{source}");
        }
    }

    #[test]
    fn plugins_named_in_another_way() {
        for source in [
            "pytest_plugins += \"_b\"",
            "pytest_plugins *= 2",
            "pytest_plugins += names",
            "names = pytest_plugins = [\"a\"]",
            "pytest_plugins, b = [\"a\"], 1",
            "[*pytest_plugins] = \"a\", \"b\"",
            "pytest_plugins[0] = \"b\"",
            "for pytest_plugins in names: pass",
            "with names as pytest_plugins: pass",
            "print(pytest_plugins := [\"a\"])",
            "print(f\"{(pytest_plugins := ['a'])}\")",
            "[0 for x in y if (pytest_plugins := x)]",
            "def pytest_plugins(): pass",
            "class pytest_plugins: pass",
            "type pytest_plugins = a",
            "try: pass\nexcept A as pytest_plugins: pass",
            "match a:\n    case [*pytest_plugins]: pass",
            "match a:\n    case {**pytest_plugins}: pass",
            "match a:\n    case str() as pytest_plugins: pass",
            "def f():\n    global pytest_plugins\n    pytest_plugins, b = c",
            "globals().update(pytest_plugins=a)",
            "settings.pytest_plugins = a",
            "del pytest_plugins",
        ] {
            assert_eq!(loads(source), ["?"], "{source}");
        }
        assert_eq!(
            loads("from .a import B as pytest_plugins"),
            ["app.web.a:B", "?"]
        );
        // The name of a module, and of a function's own variable.
        assert_eq!(
            loads("from .pytest_plugins import a"),
            ["app.web.pytest_plugins:a"]
        );
        assert_eq!(
            loads("def f():\n    global pytest_plugins\n    pytest_plugins = [\"a\"]"),
            ["a"]
        );
    }

    #[test]
    fn strings_that_spell_a_module() {
        let source = "\
\"\"\"Not a.module.\"\"\"
APPS = [\"shop\", \"shop.apps.Config\", \".core\", f\"shop.\" \"urls\", f\"{__package__}.db\"]
patch(\"app.clock.now\", new=\"a b.c\")
SCRIPT = \"app.cli:main\"
open(\"notes.txt\")
\"1.2\", \"a..b\", \"a.\", \".\", \"\", \"a:b\", \"https://a.b\", \"a/b.c\", b\"a.b\", f\"a.{b}\", \"..a\", \"...a\"
";
        assert_eq!(
            loads(source),
            [
                "\"shop.apps.Config\"",
                "\"app.web.core\"",
                "\"shop.urls\"",
                "\"app.web.db\"",
                "\"app.clock.now\"",
                "\"app.cli\"",
                "\"notes.txt\"",
                "\"app.a\"",
            ]
        );
    }

    #[test]
    fn the_guard_around_a_load() {
        let source = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import a
    from b import *
    __import__(\"c\")
else:
    import d
if __name__ == \"__main__\":
    import e
    \"f.g\"
";
        assert_eq!(
            loads(source),
            [
                "typing:TYPE_CHECKING",
                "a TypeChecking",
                "b:* TypeChecking",
                "c TypeChecking",
                "d",
                "e MainGuard",
                "\"f.g\" MainGuard",
            ]
        );
        let module = parse_module(source).unwrap();
        let model = crate::analyze_module(&module, source, PythonVersion::PY315.into());
        let guarded = (model.import_statements()).filter(|import| import.in_type_checking());
        assert_eq!(guarded.count(), 2);
    }

    #[test]
    fn the_written_form_of_a_load() {
        let source = "import a\nfrom b import *\nfrom c import d\nif __name__ == \"__main__\":\n    __import__(f\"e.{x}\"), __import__(x), \"f.g\"\n";
        let identity = ModuleIdentity {
            name: "app",
            is_package: false,
            root_is_package: false,
        };
        let found = loads_in(source, identity);
        let written = |load: &ModuleLoad| serde_json::to_string(load).unwrap();
        let written: Vec<String> = found.iter().map(written).collect();
        let expected = [
            r#"{"span":{"start":7,"end":8},"target":{"module":"a"},"guard":null}"#,
            r#"{"span":{"start":9,"end":24},"target":{"star":"b"},"guard":null}"#,
            r#"{"span":{"start":39,"end":40},"target":{"from":{"module":"c","name":"d"}},"guard":null}"#,
            r#"{"span":{"start":72,"end":92},"target":{"under":"e."},"guard":"main_guard"}"#,
            r#"{"span":{"start":94,"end":107},"target":"open","guard":"main_guard"}"#,
            r#"{"span":{"start":109,"end":114},"target":{"spelled":"f.g"},"guard":"main_guard"}"#,
        ];
        assert_eq!(written, expected);
        let read = expected.map(|load| serde_json::from_str::<ModuleLoad>(load).unwrap());
        assert_eq!(read[..], found);
    }

    #[test]
    fn module_names_passed_to_importlib() {
        for (name, package, head, absolute) in [
            ("pkg.config", None, false, Some("pkg.config")),
            ("pkg.config", Some("other"), false, Some("pkg.config")),
            ("pkg.parser.", None, true, Some("pkg.parser.")),
            ("", None, true, Some("")),
            (".config", Some("pkg"), false, Some("pkg.config")),
            (".", Some("pkg.parser"), false, Some("pkg.parser")),
            ("..base", Some("pkg.parser"), false, Some("pkg.base")),
            ("..", Some("pkg.parser"), false, Some("pkg")),
            ("...base", Some("pkg.parser"), false, None),
            (".config", None, false, None),
            (".config", Some(""), false, None),
            (".parser.", Some("pkg"), true, Some("pkg.parser.")),
            (".p", Some("pkg"), true, Some("pkg.p")),
            (".", Some("pkg.parser"), true, None),
            ("..", Some("pkg.parser"), true, None),
        ] {
            assert_eq!(
                absolute_module_name(name, package, head).as_deref(),
                absolute,
                "{name:?} {package:?} {head}"
            );
        }
    }
}
