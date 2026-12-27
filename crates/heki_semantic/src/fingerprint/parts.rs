//! The hash of a module in two levels: what its import runs, and what each of its functions and
//! classes runs later, with the names that lead from one to another.

use super::functions::Functions;
use super::{FunctionFingerprint, digest, reduced, suites};
use crate::guards::is_main_guard;
use crate::module_loads::IMPORTERS;
use crate::name_uses::{NameUses, literal_getattr};
use crate::{
    GuardKind, ModuleIdentity, ModuleImport, NameResolution, ScopeId, ScopeKind, SemanticModel,
    mangling, resolve_relative_module,
};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Operator, Stmt, Suite, UnaryOp};
use heki_ast::{ParsedModule, Ranged, dotted_name};
use heki_env::RuntimeProfile;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The key of the code under `if __name__ == "__main__":` in [`ModuleFingerprints::symbol_fps`].
const SCRIPT: &str = "__main__";

/// What an edge leads to when the code may use any name of the module.
const ANY_NAME: &str = "*";

/// The hook that serves the names a module does not bind (PEP 562).
const MODULE_GETATTR: &str = "__getattr__";

/// The builtin functions that read or change names the source does not tell.
const DYNAMIC_BUILTINS: [&str; 9] = [
    "__builtins__",
    "delattr",
    "eval",
    "exec",
    "getattr",
    "globals",
    "locals",
    "setattr",
    "vars",
];

/// Attributes and functions of the standard library that give the namespace of a module, or the
/// module.
const NAMESPACES: [&str; 4] = ["__globals__", "f_globals", "f_locals", "getmodule"];

/// The names under which others read the annotations of the module.
const MODULE_ANNOTATIONS: [&str; 2] = ["__annotate__", "__annotations__"];

/// The modules whose generic types keep what they get in brackets and call nothing of it.
const GENERIC_TYPES: [&str; 4] = ["builtins", "collections", "collections.abc", "typing"];

/// The longest name that is told, in bytes: many edges can repeat it.
pub(super) const LONGEST_NAME: usize = 255;

/// The hashes of a module in parts ([`module_fingerprints`]), for a caller that keeps a result
/// while the code behind it stays the same, though other code of the file changes.
///
/// [`Self::module_init_fp`] and [`Self::symbol_fps`] hold each statement once, in the form
/// [`crate::semantic_fingerprint`] gives it, and are equal when that is. [`Self::top_level`] and
/// [`Self::functions`] hold each statement once too, but count every `pass` and which statements
/// share a line, so that equal hashes tell which line of one version is which of the other.
///
/// [`Self::same_for`] compares two versions of a file by the names that a caller uses. A caller
/// that reads the fields has to follow the edges as it does: a symbol whose own hash is equal can
/// still run a changed one. For a caller that has recorded a run, the functions that ran and
/// [`Self::top_level`] are enough: those a function calls are in the record too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModuleFingerprints {
    /// The [`crate::semantic_fingerprint`].
    pub module: blake3::Hash,
    /// The hash of the module without the bodies of its functions, but with which of them are
    /// generators, and with the statements that share a line: also of the functions that
    /// nothing uses, with their names, parameters and annotations, which other code can look at
    /// without a call. [`Self::module_init_fp`] leaves these out where the import does not need
    /// them.
    pub top_level: blake3::Hash,
    /// The lines on which a statement outside of these bodies starts that Python runs. Those of
    /// two modules with an equal [`Self::top_level`] stand for each other in this order.
    pub top_level_lines: Vec<u32>,
    /// Every function and method of the module, also those in functions, in the order of the
    /// source. The body of one that `if TYPE_CHECKING:` keeps from being defined, or whose name is
    /// longer than 255 bytes, counts to the code around it instead.
    pub functions: Vec<FunctionFingerprint>,
    /// What the import of the module runs, in its order: the statements of the module body and of
    /// the bodies of classes, and of a function its decorators, parameters, defaults, annotations
    /// and type parameters. It says nothing of the functions they call ([`Self::init_edges`]).
    ///
    /// A `def` or `class` statement of the module body counts to its symbol alone when it evaluates
    /// nothing but constants, no code that the import or the `__getattr__` of the module leads to
    /// uses the name, no other code binds it, and no import statement follows or is lazy, which may
    /// lead back to the module. So a new function below the imports without a decorator, a computed
    /// default, or an annotation that Python evaluates at once leaves this hash as it is.
    pub module_init_fp: blake3::Hash,
    /// What runs later, by the name the module body binds: the body of a function, or the bodies of
    /// the methods of a class and of the classes in it. Several definitions of a name (under `if`
    /// and `else`, overloads) are in one hash. `__main__` is the code under
    /// `if __name__ == "__main__":`. A name without an entry is bound by a statement in
    /// [`Self::module_init_fp`], or not at all.
    pub symbol_fps: FxHashMap<String, blake3::Hash>,
    /// The symbols each symbol may use, sorted: those its definition names, in bases, decorators
    /// and annotations too, also in quotes. A local variable that has the name of a symbol counts
    /// as a use of it. A variable that functions bind through `global` leads to those functions,
    /// and `__annotations__` to the variables that the module body annotates.
    /// `*` stands for any name of the module ([`Self::intra_module_is_open`]). What uses no symbol
    /// has no entry.
    pub symbol_edges: FxHashMap<String, Vec<String>>,
    /// The symbols whose code the import of the module may run, `*` among them, sorted, each with
    /// the ways it gets there. An annotation that only names a symbol, alone or in the brackets of
    /// a generic type of the standard library, is none.
    ///
    /// A caller that knows that something a symbol is handed to does not run it, such as a
    /// decorator that only marks a function, can take those edges out of both versions before it
    /// compares them. Then the code that runs the symbol later has to be among the names it asks
    /// for.
    pub init_edges: Vec<InitEdge>,
    /// Some edge leads to `*`: code of the module calls `globals`, `locals`, `vars`, `setattr`,
    /// `delattr`, `eval`, `exec` or `__import__`, or `getattr` with a computed name
    /// (`getattr(x, "name")` counts as `x.name`), `dir()`, or `import_module`, reads `sys.modules`
    /// or the namespace of a function or a frame, or uses the module as an object. What such code
    /// uses the edges do not tell.
    /// `false` does not prove that no other module does so.
    pub intra_module_is_open: bool,
}

/// One way in which the import of a module may run the code of a symbol of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InitEdge {
    pub symbol: String,
    pub by: InitUse,
}

/// How the import of a module uses a symbol ([`InitEdge`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InitUse {
    /// A statement that the import runs reads the name: `X = compute()`, `HANDLERS = [handle]`. Or
    /// the body of the class reads the name of a method or a class it defines.
    Read,
    /// A decorator of the symbol or of a method in it, a base class, a metaclass, or an object that
    /// a class body binds a name to (`__set_name__`) gets it. The name is the one it is imported
    /// by, `package.module.name` for `@name(...)` after `from package.module import name`, or
    /// `builtins.name`. `None` where the source does not tell one: another expression, a name of
    /// this module, one that is bound more than once or that a later star import may bind, or one
    /// of more than 255 bytes.
    HandedTo(Option<String>),
}

impl ModuleFingerprints {
    /// Whether importing the module and using `names` of it runs the same code of this file in two
    /// versions of it, which Python compiles both. `names` are all names of the module that code
    /// outside of it uses in the run: `from module import a`, `module.a`, `"module.a"` in a string,
    /// those a framework looks for by itself (`setup_module`, what `unittest.main()` finds, a class
    /// that a string names outside of an annotation), those another module gets that this one runs
    /// and that leads back here (a circular import, a package that hands its names on), and
    /// `__main__` for a script.
    ///
    /// `false` proves no difference. `true` says nothing of the code of other modules, nor of what
    /// [`crate::semantic_fingerprint`] leaves out, such as docstrings and line numbers. Nor does it
    /// tell a function defined above from one defined below a call of the module body that leads
    /// into another module, or loads one, which looks the function up here by itself. Nor does it
    /// see that the code reads the module through `from __main__ import name`, through
    /// `sys.modules` where `sys` got another name by assignment, or, before Python 3.14, through
    /// `__annotations__` in the body of a class.
    pub fn same_for<'n>(
        &'n self,
        other: &'n Self,
        names: impl IntoIterator<Item = &'n str>,
    ) -> bool {
        let names: Vec<&str> = names.into_iter().collect();
        self.module_init_fp == other.module_init_fp
            && (self.reached(&names)).is_some_and(|code| Some(code) == other.reached(&names))
    }

    /// The hashes of the code that the import of the module and a use of `names` may run, `None`
    /// when that may be any code of the module.
    fn reached(&self, names: &[&str]) -> Option<BTreeMap<&str, &blake3::Hash>> {
        let used = names
            .iter()
            .copied()
            .chain(used_at_import(&self.init_edges));
        let reached = reached_from(used, &self.symbol_edges);
        let code = |name: &&str| self.symbol_fps.get_key_value(*name);
        let is_open = reached.contains(ANY_NAME) || names.contains(&"__dict__");
        (!is_open).then(|| {
            (reached.iter().filter_map(code))
                .map(|(n, h)| (n.as_str(), h))
                .collect()
        })
    }
}

/// The names of `init_edges`, and the hook that the import may run too: it serves a name with a
/// symbol as well, where its definition did not run yet.
fn used_at_import(init_edges: &[InitEdge]) -> impl Iterator<Item = &str> {
    let symbols = init_edges.iter().map(|edge| edge.symbol.as_str());
    symbols.chain([MODULE_GETATTR])
}

/// The `names`, and those that `edges` lead to from them.
fn reached_from<'n>(
    names: impl Iterator<Item = &'n str>,
    edges: &'n FxHashMap<String, Vec<String>>,
) -> FxHashSet<&'n str> {
    let mut seen: FxHashSet<&str> = names.collect();
    let mut open: Vec<&str> = seen.iter().copied().collect();
    while let Some(name) = open.pop() {
        let used = edges.get(name).into_iter().flatten().map(String::as_str);
        open.extend(used.filter(|name| seen.insert(name)));
    }
    seen
}

/// The [`ModuleFingerprints`] of `module`, which was parsed from `source`, is imported as
/// `identity` tells and runs under `profile`; `model` was built from them. Computed by walks over
/// the module, which take more stack the deeper the code is nested, as [`crate::analyze_module`]
/// does.
pub fn module_fingerprints(
    module: &ParsedModule,
    source: &str,
    model: &SemanticModel,
    identity: ModuleIdentity<'_>,
    profile: RuntimeProfile,
) -> ModuleFingerprints {
    let body = reduced(module, source, model, false);
    let whole = digest(std::slice::from_ref(&body), source);
    let functions = Functions::of(module, source, model, profile);
    let uses = NameUses::of(&body, |_| false);
    let mut edges = Edges::of(&body, &uses.bindings, model, identity, profile);
    let sorted = |names: &FxHashSet<&str>| {
        let mut names: Vec<String> = (names.iter())
            .filter(|name| edges.defined.contains(*name) || edges.read.contains_key(*name))
            .map(|name| (*name).to_owned())
            .collect();
        names.sort_unstable();
        names
    };
    let read = sorted(&edges.init)
        .into_iter()
        .map(|symbol| (symbol, InitUse::Read));
    let handed = std::mem::take(&mut edges.handed).into_iter();
    let handed = handed.map(|(symbol, to)| (symbol.to_owned(), InitUse::HandedTo(to)));
    let mut init_edges: Vec<InitEdge> = (read.chain(handed))
        .map(|(symbol, by)| InitEdge { symbol, by })
        .collect();
    init_edges.sort_unstable();
    let symbol_edges: FxHashMap<String, Vec<String>> = (edges.read.iter())
        .map(|(name, names)| ((*name).to_owned(), sorted(names)))
        .filter(|(_, names)| !names.is_empty())
        .collect();

    // The order of the statements counts where the import or a script may use the name, where more
    // than one of them binds it, and for a module that an import loads and that leads back here:
    // a lazy one when its name is first used.
    let at_import = reached_from(used_at_import(&init_edges), &symbol_edges);
    let last_import = (model.imports.iter())
        .filter(|import| model.scopes[import.scope.0 as usize].kind != ScopeKind::Function)
        .filter(|import| model.runs_on_import(import.span.start))
        .map(|import| {
            let is_lazy = import.is_lazy || import.lazy_open;
            if is_lazy { u32::MAX } else { import.span.start }
        })
        .max();
    let scripts = (model.guards.iter()).filter(|guard| guard.kind == GuardKind::MainGuard);
    let script = scripts.map(|guard| guard.span.start).min();
    let stands_alone = |stmt: &&Stmt| {
        let at = stmt.start().to_u32();
        definition_name(stmt).is_some_and(|name| {
            !edges.placed.contains(name)
                && !(at_import.contains(name) || at_import.contains(ANY_NAME))
                && uses.bindings_of(name) == 1
                && last_import < Some(at)
                && script.is_none_or(|script| at < script)
                && edges.last_star.is_none()
        })
    };
    let alone: FxHashSet<String> = (body.iter().filter(stands_alone))
        .filter_map(definition_name)
        .map(str::to_owned)
        .collect();
    let (alone, mut init): (Suite, Suite) = (body.into_iter())
        .partition(|stmt| definition_name(stmt).is_some_and(|name| alone.contains(name)));
    let mut later: BTreeMap<String, Vec<Suite>> = BTreeMap::new();
    for stmt in alone {
        let name = definition_name(&stmt).unwrap_or_default().to_owned();
        later.insert(name, vec![std::iter::once(stmt).collect()]);
    }
    take_later_code(&mut init, None, &mut later);
    let is_open = at_import.contains(ANY_NAME)
        || symbol_edges.values().flatten().any(|name| name == ANY_NAME);
    ModuleFingerprints {
        module: whole,
        top_level: functions.top_level,
        top_level_lines: functions.top_level_lines,
        functions: functions.found,
        module_init_fp: digest(&[init], source),
        symbol_fps: (later.into_iter())
            .map(|(name, code)| (name, digest(&code, source)))
            .collect(),
        intra_module_is_open: is_open,
        symbol_edges,
        init_edges,
    }
}

/// The name a `def` or `class` statement binds.
fn definition_name(stmt: &Stmt) -> Option<&str> {
    match stmt {
        Stmt::FunctionDef(def) => Some(def.name.as_str()),
        Stmt::ClassDef(def) => Some(def.name.as_str()),
        _ => None,
    }
}

/// Whether `expr` runs no code of its own, the parts of a display aside.
fn is_constant(expr: &Expr) -> bool {
    match expr {
        // The class machinery reads names such as `__slots__`.
        Expr::Name(name) => !name.ctx.is_load() && !name.id.starts_with("__"),
        Expr::UnaryOp(unary) => {
            matches!(unary.op, UnaryOp::USub | UnaryOp::UAdd)
                && unary.operand.is_number_literal_expr()
        }
        Expr::Tuple(tuple) => tuple.ctx.is_load(),
        Expr::List(list) => list.ctx.is_load(),
        Expr::Dict(dict) => dict.items.is_empty(),
        expr => expr.is_literal_expr(),
    }
}

/// The variable that an assignment to `target` binds, empty for an attribute or an element.
fn variable(target: &Expr) -> &str {
    target.as_name_expr().map_or("", |name| name.id.as_str())
}

/// Whether an attribute or a function of this name gives a namespace or a module.
fn gives_names(name: &str) -> bool {
    NAMESPACES.contains(&name) || IMPORTERS.contains(&name)
}

/// Moves what runs after the import out of `suite`, a part of the module body or of a class in it:
/// the bodies of functions, to the name the module body gives them or the class around them, and
/// the clauses of a script.
fn take_later_code(
    suite: &mut Suite,
    class: Option<&str>,
    later: &mut BTreeMap<String, Vec<Suite>>,
) {
    for stmt in suite.iter_mut() {
        match stmt {
            Stmt::FunctionDef(def) => {
                let name = class.unwrap_or(def.name.as_str());
                let body = std::mem::take(&mut def.body);
                later.entry(name.to_owned()).or_default().push(body);
            }
            Stmt::ClassDef(def) => {
                let name = class.unwrap_or(def.name.as_str()).to_owned();
                // A class without a method has an entry too, for the names it uses.
                later.entry(name.clone()).or_default();
                take_later_code(&mut def.body, Some(&name), later);
            }
            Stmt::If(branch) if class.is_none() => {
                let clauses = (branch.elif_else_clauses.iter_mut())
                    .map(|clause| (clause.test.as_ref(), &mut clause.body));
                for (test, body) in
                    std::iter::once((Some(&*branch.test), &mut branch.body)).chain(clauses)
                {
                    if test.is_some_and(is_main_guard) {
                        later
                            .entry(SCRIPT.to_owned())
                            .or_default()
                            .push(std::mem::take(body));
                    } else {
                        take_later_code(body, None, later);
                    }
                }
            }
            stmt => {
                for suite in suites(stmt) {
                    take_later_code(suite, class, later);
                }
            }
        }
    }
}

/// Finds the names each symbol and the import of the module use.
struct Edges<'m> {
    /// The names of the module: those its body binds, and those a function binds through `global`.
    /// Each with the name that edges tell for it: [`ANY_NAME`] when it is too long to repeat.
    names: FxHashMap<&'m str, &'m str>,
    /// The names bound to the module itself or to a package around it, each with the attributes
    /// that lead from there to the module.
    itself: FxHashMap<&'m str, Vec<&'m str>>,
    /// What the imports of the module body bind, by its full name.
    imported: FxHashMap<&'m str, String>,
    /// How often any code binds a name.
    bindings: &'m FxHashMap<&'m str, u32>,
    /// Where the last star import stands that may run.
    last_star: Option<u32>,
    /// Where an import takes a name from the module itself.
    own_imports: FxHashSet<u32>,
    /// The names bound to the module `sys`.
    sys: FxHashSet<&'m str>,
    /// Those of [`PLAIN_DECORATORS`] that are the builtins here.
    plain_decorators: Vec<&'static str>,
    /// The names bound to what gives a namespace or loads modules.
    dynamic: FxHashSet<&'m str>,
    /// `getattr` is the builtin here.
    has_builtin_getattr: bool,
    /// Some code here reads the builtin `dir`, and not only a parameter of this name.
    has_builtin_dir: bool,
    /// Python evaluates no annotation until it is asked for one.
    deferred_annotations: bool,
    /// The symbol whose definition is visited.
    owner: Option<&'m str>,
    /// The class around the code, for the names it mangles.
    class: Option<String>,
    /// The functions in the bodies of all classes, as the compiler spells their names, and the
    /// classes there, as they are written.
    members: FxHashSet<&'m str>,
    /// What the class body that is visited has bound to a `property`, in the statements right above
    /// that run one after another.
    properties: FxHashSet<String>,
    /// The import runs the code.
    at_import: bool,
    in_annotation: bool,

    /// The functions and classes of the module body.
    defined: FxHashSet<&'m str>,
    /// The symbols whose definition the import has to find in its place: it evaluates more than
    /// constants, or the import needs the name to be bound.
    placed: FxHashSet<&'m str>,
    read: FxHashMap<&'m str, FxHashSet<&'m str>>,
    /// What the import reads.
    init: FxHashSet<&'m str>,
    /// What the import hands to a decorator, a base class or a metaclass, by its full name.
    handed: FxHashSet<(&'m str, Option<String>)>,
}

/// The builtin decorators, which do not call what they decorate.
const PLAIN_DECORATORS: [&str; 3] = ["classmethod", "property", "staticmethod"];

impl<'m> Edges<'m> {
    fn of(
        body: &Suite,
        bindings: &'m FxHashMap<&'m str, u32>,
        model: &'m SemanticModel,
        identity: ModuleIdentity<'m>,
        profile: RuntimeProfile,
    ) -> Self {
        // A scope keeps the first place that binds a name, which `TYPE_CHECKING` may guard.
        let bound = (model.scopes[0].bindings.iter())
            .map(|binding| binding.name.as_str())
            .filter(|name| bindings.contains_key(name));
        let own = [SCRIPT, ANY_NAME].into_iter().chain(MODULE_ANNOTATIONS);
        let is_long = |name: &&str| name.len() > LONGEST_NAME;
        let names: FxHashMap<&str, &str> = (model.scopes.iter())
            .flat_map(|scope| scope.global_decls.iter().map(String::as_str))
            .chain(bound)
            .chain(own)
            .map(|name| (name, if is_long(&name) { ANY_NAME } else { name }))
            .collect();
        let long: FxHashSet<&str> = names.keys().copied().filter(is_long).collect();
        let stars = model
            .star_imports
            .iter()
            .filter(|star| !star.in_type_checking);
        let last_star = stars.map(|star| star.span.start).max();
        let is_builtin = |name: &&str| last_star.is_none() && !bindings.contains_key(name);
        let reads_dir = |(name, from): &(String, NameResolution)| {
            name == "dir" && matches!(from, NameResolution::Global | NameResolution::Builtin)
        };
        let has_builtin_dir = !names.contains_key("dir")
            && (model.scopes.iter()).any(|scope| scope.reads.iter().any(reads_dir));
        let nested = model
            .classes
            .iter()
            .filter(|class| class.parent_class.is_some());
        let methods = model.classes.iter().flat_map(|class| &class.methods);
        let members = methods.chain(nested.map(|class| &class.name));
        let mut edges = Self {
            names,
            itself: FxHashMap::default(),
            imported: FxHashMap::default(),
            bindings,
            last_star,
            own_imports: FxHashSet::default(),
            sys: FxHashSet::default(),
            plain_decorators: PLAIN_DECORATORS.into_iter().filter(is_builtin).collect(),
            dynamic: FxHashSet::default(),
            has_builtin_getattr: is_builtin(&"getattr"),
            has_builtin_dir,
            deferred_annotations: model.has_future_annotations
                || profile.pep649_deferred_annotations,
            owner: None,
            class: None,
            members: members.map(String::as_str).collect(),
            properties: FxHashSet::default(),
            at_import: true,
            in_annotation: false,
            defined: FxHashSet::from_iter([SCRIPT, ANY_NAME]),
            read: (long.iter())
                .map(|name| (*name, FxHashSet::from_iter([ANY_NAME])))
                .collect(),
            placed: long,
            init: FxHashSet::default(),
            handed: FxHashSet::default(),
        };
        for import in model
            .imports
            .iter()
            .filter(|import| !import.in_type_checking)
        {
            edges.note_import(import, identity);
        }
        edges.visit_body(body);
        edges
    }

    /// Notes what `import` binds to the module itself or to a package around it, and to modules
    /// that give namespaces.
    fn note_import(&mut self, import: &'m ModuleImport, identity: ModuleIdentity<'m>) {
        let name = import.imported_name.as_str();
        let from = import.module.as_deref();
        let path = if import.is_from {
            let module = resolve_relative_module(
                identity.name,
                identity.is_package,
                import.level,
                from,
                identity.root_is_package,
            );
            let Some(module) = module else {
                return;
            };
            if module == identity.name {
                self.own_imports.insert(import.span.start);
            }
            self.note_loaded(&module, identity);
            if module.is_empty() {
                name.to_owned()
            } else {
                format!("{module}.{name}")
            }
        } else {
            self.note_loaded(name, identity);
            let bound = if import.has_alias {
                name
            } else {
                &import.bound_name
            };
            bound.to_owned()
        };
        if let Some(rest) = identity.name.strip_prefix(&path)
            && (rest.is_empty() || rest.starts_with('.'))
        {
            let below: Vec<&str> = rest.split('.').skip(1).collect();
            let known = self.itself.insert(&import.bound_name, below.clone());
            if known.is_some_and(|known| known != below) {
                self.init.insert(ANY_NAME);
            }
        }
        if path == "sys" {
            self.sys.insert(&import.bound_name);
        }
        if path == "sys.modules"
            || path.split('.').next() == Some("builtins")
            || import.is_from && gives_names(name)
        {
            self.dynamic.insert(&import.bound_name);
        }
        let holds_import = Some(import.span.start) > self.last_star;
        if import.scope == ScopeId(0) && holds_import && path.len() <= LONGEST_NAME {
            self.imported.insert(&import.bound_name, path);
        }
    }

    /// The import of a module below this one binds its name here too.
    fn note_loaded(&mut self, module: &str, identity: ModuleIdentity<'_>) {
        let below = module
            .strip_prefix(identity.name)
            .map(|below| below.trim_start_matches('.'));
        if let Some(child) = below.and_then(|below| below.split('.').next()) {
            self.placed.extend(self.names.get(child));
        }
    }

    /// Runs `visit` for code that the import runs, or does not.
    fn when(&mut self, at_import: bool, visit: impl FnOnce(&mut Self)) {
        let around = std::mem::replace(&mut self.at_import, at_import);
        visit(self);
        self.at_import = around;
    }

    /// Runs `visit` for the definition of `name`, which is a part of the symbol around it.
    fn define(&mut self, name: &str, visit: impl FnOnce(&mut Self)) {
        let around = self.owner;
        self.owner = around.or_else(|| self.names.get(name).copied());
        visit(self);
        self.owner = around;
    }

    /// Notes that the import, if it runs the definition that is visited, hands the symbol to what
    /// `to` names, or to what it calls.
    fn hand_over(&mut self, to: Option<&Expr>) {
        if let Some(owner) = self.owner.filter(|_| self.at_import) {
            let to = to.and_then(|to| self.full_name(to));
            self.handed.insert((owner, to));
        }
    }

    /// The class body that is visited binds a name to `value`: Python hands the class to an object
    /// that asks for it.
    fn hold(&mut self, value: Option<&Expr>) {
        let is_builtin = |value: &Expr| {
            let is_container = matches!(value, Expr::Tuple(_) | Expr::List(_) | Expr::Dict(_));
            is_constant(value) || is_container || matches!(value, Expr::Set(_) | Expr::Lambda(_))
        };
        if self.class.is_some() && !value.is_some_and(is_builtin) {
            self.hand_over(value);
        }
    }

    /// The name [`InitUse::HandedTo`] tells for `expr`.
    fn full_name(&self, expr: &Expr) -> Option<String> {
        let name = dotted_name(match expr {
            Expr::Call(call) => &call.func,
            Expr::Subscript(subscript) => &subscript.value,
            expr => expr,
        })?;
        let first = name.split('.').next()?;
        let from = match self.bindings.get(first) {
            None if self.last_star.is_none() => &format!("builtins.{first}"),
            Some(1) => self.imported.get(first)?,
            _ => return None,
        };
        let rest = &name[first.len()..];
        (from.len() + rest.len() <= LONGEST_NAME).then(|| format!("{from}{rest}"))
    }

    fn note_use(&mut self, name: &'m str) {
        if self.at_import || self.owner.is_none() {
            self.init.insert(name);
        }
        if let Some(owner) = self.owner.filter(|owner| *owner != name) {
            self.read.entry(owner).or_default().insert(name);
        }
    }

    /// `name` as the compiler spells it here.
    fn spelled<'n>(&self, name: &'n str) -> Cow<'n, str> {
        match &self.class {
            Some(class) => mangling::mangle(class, name),
            None => name.into(),
        }
    }

    /// The name of the module that `name` is, unless it is a local variable.
    fn symbol(&self, name: &str) -> Option<&'m str> {
        self.names.get(self.spelled(name).as_ref()).copied()
    }

    fn read_name(&mut self, name: &str) {
        if DYNAMIC_BUILTINS.contains(&name) || gives_names(name) || self.dynamic.contains(name) {
            self.note_use(ANY_NAME);
        }
        let is_member = |name: &str| self.members.contains(name);
        if self.at_import
            && self.class.is_some()
            && (is_member(name) || is_member(&self.spelled(name)))
        {
            self.init.extend(self.owner);
        }
        if let Some(name) = self.symbol(name) {
            self.note_use(name);
        }
    }

    /// Notes what a name or a chain of attributes that starts at one reads of the module itself.
    fn read_path(&mut self, path: &[Cow<'_, str>], stored: bool) {
        let below = path
            .first()
            .and_then(|first| self.itself.get(first.as_ref()));
        let Some((below, path)) = below.zip(path.get(1..)) else {
            return;
        };
        let shared = below.iter().zip(path).take_while(|(a, b)| a == b).count();
        match path.get(shared) {
            Some(name) if shared == below.len() => {
                // `module.__dict__` gives every name, and `__getattr__` serves an unknown one.
                let known = self.names.get(name.as_ref()).filter(|_| !stored);
                self.note_use(known.copied().unwrap_or(ANY_NAME));
            }
            Some(_) => {}
            None => self.note_use(ANY_NAME),
        }
    }

    /// The decorators of `def` that may call what they decorate: all but the builtin ones and the
    /// methods of a property of the class body.
    fn calling_decorators<'d>(&mut self, def: &'d ast::StmtFunctionDef) -> Vec<&'d ast::Decorator> {
        let mut is_property = false;
        let mut calling = Vec::new();
        for decorator in &def.decorator_list {
            match &decorator.expression {
                Expr::Name(name) if self.plain_decorators.contains(&name.id.as_str()) => {
                    is_property |= name.id.as_str() == "property";
                }
                Expr::Attribute(method)
                    if matches!(method.attr.as_str(), "getter" | "setter" | "deleter")
                        && (method.value.as_name_expr())
                            .is_some_and(|name| self.properties.contains(name.id.as_str())) =>
                {
                    is_property = true;
                }
                _ => calling.push(decorator),
            }
        }
        if is_property && calling.is_empty() && self.class.is_some() {
            self.properties.insert(def.name.to_string());
        } else {
            self.properties.remove(def.name.as_str());
        }
        calling
    }

    /// An annotation, which the import evaluates when `runs`: a name alone in it, or in the
    /// brackets of a generic type of the standard library, is only loaded, which fails where it is
    /// not bound yet. Any other type may call what it gets.
    fn annotation(&mut self, expr: &Expr, runs: bool) {
        match expr {
            Expr::Name(name) => {
                self.when(false, |edges| edges.visit_expr(expr));
                let loaded = self.symbol(&name.id).filter(|_| runs);
                self.placed.extend(loaded);
            }
            Expr::Subscript(subscript) if !runs || self.is_generic_type(&subscript.value) => {
                self.when(runs, |edges| edges.visit_expr(&subscript.value));
                self.annotation(&subscript.slice, runs);
            }
            Expr::BinOp(either) if either.op == Operator::BitOr && !runs => {
                self.annotation(&either.left, runs);
                self.annotation(&either.right, runs);
            }
            Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. }) => {
                elts.iter().for_each(|expr| self.annotation(expr, runs));
            }
            _ => self.when(runs, |edges| edges.visit_expr(expr)),
        }
    }

    fn is_generic_type(&self, expr: &Expr) -> bool {
        let name = self.full_name(expr);
        (name.as_ref().and_then(|name| name.rsplit_once('.')))
            .is_some_and(|(module, _)| GENERIC_TYPES.contains(&module))
    }

    /// The object and the name of `object.name` and `getattr(object, "name")`.
    fn attribute<'e>(&self, expr: &'e Expr) -> Option<(&'e Expr, Cow<'e, str>)> {
        match expr {
            Expr::Attribute(attribute) => Some((&attribute.value, self.spelled(&attribute.attr))),
            Expr::Call(call) if self.has_builtin_getattr => {
                literal_getattr(call).map(|(object, name)| (object, name.into()))
            }
            _ => None,
        }
    }

    /// Visits a chain of attributes, all of it in one step. Returns whether `last` is one.
    fn visit_attributes(&mut self, last: &Expr) -> bool {
        let (mut path, mut start) = (Vec::new(), last);
        while let Some((object, name)) = self.attribute(start) {
            if let Expr::Call(getattr) = start {
                let default = getattr.arguments.args.iter().skip(2);
                default.for_each(|default| self.visit_expr(default));
            }
            path.push(name);
            start = object;
        }
        if path.is_empty() {
            return false;
        }
        if path.iter().any(|name| gives_names(name)) {
            self.note_use(ANY_NAME);
        }
        let Expr::Name(name) = start else {
            self.visit_expr(start);
            return true;
        };
        path.push(name.id.as_str().into());
        path.reverse();
        if self.sys.contains(path[0].as_ref()) && path[1] == "modules" {
            self.note_use(ANY_NAME);
        }
        self.read_name(&name.id);
        let stored = (last.as_attribute_expr()).is_some_and(|last| !last.ctx.is_load());
        self.read_path(&path, stored);
        true
    }

    /// The import runs more of the definition that is visited than constants.
    fn evaluate(&mut self) {
        if self.at_import {
            self.placed.extend(self.owner);
        }
    }

    /// The clause of an `if` statement of the module body.
    fn visit_clause(&mut self, test: Option<&Expr>, body: &[Stmt]) {
        test.into_iter().for_each(|test| self.visit_expr(test));
        if test.is_some_and(is_main_guard) {
            self.define(SCRIPT, |edges| {
                edges.when(false, |edges| edges.visit_body(body))
            });
        } else {
            self.visit_body(body);
        }
    }
}

impl Visitor<'_> for Edges<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        if self.at_import && self.owner.is_none() {
            self.defined
                .extend(definition_name(stmt).and_then(|name| self.names.get(name)));
        }
        let may_do_more = !matches!(
            stmt,
            Stmt::FunctionDef(_)
                | Stmt::ClassDef(_)
                | Stmt::Assign(_)
                | Stmt::AnnAssign(_)
                | Stmt::Expr(_)
        );
        if self.at_import && may_do_more {
            self.evaluate();
            self.properties.clear();
            if !matches!(stmt, Stmt::If(_) | Stmt::Try(_)) {
                self.hold(None);
            }
        }
        match stmt {
            Stmt::FunctionDef(def) if self.at_import => self.define(&def.name, |edges| {
                for decorator in edges.calling_decorators(def) {
                    edges.hand_over(Some(&decorator.expression));
                    edges.visit_decorator(decorator);
                }
                def.type_params
                    .iter()
                    .for_each(|p| edges.visit_type_params(p));
                edges.visit_parameters(&def.parameters);
                def.returns.iter().for_each(|e| edges.visit_annotation(e));
                edges.when(false, |edges| edges.visit_body(&def.body));
            }),
            Stmt::ClassDef(def) => {
                self.properties.remove(def.name.as_str());
                self.define(&def.name, |edges| {
                    for decorator in &def.decorator_list {
                        edges.hand_over(Some(&decorator.expression));
                        edges.visit_decorator(decorator);
                    }
                    def.type_params
                        .iter()
                        .for_each(|p| edges.visit_type_params(p));
                    if let Some(given) = &def.arguments {
                        given
                            .args
                            .iter()
                            .for_each(|base| edges.hand_over(Some(base)));
                        for keyword in &given.keywords {
                            match keyword.arg.as_deref() {
                                Some("metaclass") => edges.hand_over(Some(&keyword.value)),
                                Some(_) => {}
                                None => edges.hand_over(None),
                            }
                        }
                        edges.visit_arguments(given);
                    }
                    let class = edges.class.replace(def.name.to_string());
                    let properties = std::mem::take(&mut edges.properties);
                    edges.visit_body(&def.body);
                    (edges.class, edges.properties) = (class, properties);
                })
            }
            Stmt::If(branch) if self.at_import && self.owner.is_none() => {
                self.visit_clause(Some(&branch.test), &branch.body);
                for clause in &branch.elif_else_clauses {
                    self.visit_clause(clause.test.as_ref(), &clause.body);
                }
            }
            Stmt::Assign(assign) => {
                let binds_it = assign.targets.iter().all(Expr::is_name_expr);
                self.hold(binds_it.then_some(&*assign.value));
                visitor::walk_stmt(self, stmt);
            }
            Stmt::AnnAssign(assign) => {
                if let Some(value) = &assign.value {
                    self.hold(Some(value));
                    self.visit_expr(value);
                }
                let name = variable(&assign.target);
                if self.owner.is_none() {
                    for hook in MODULE_ANNOTATIONS {
                        self.read
                            .entry(hook)
                            .or_default()
                            .extend(self.names.get(name));
                    }
                }
                self.define(name, |edges| {
                    edges.visit_annotation(&assign.annotation);
                });
                self.visit_expr(&assign.target);
            }
            // Python reads the variable before it binds it.
            Stmt::AugAssign(assign) => {
                self.read_name(variable(&assign.target));
                visitor::walk_stmt(self, stmt);
            }
            // Its value is evaluated when it is asked for.
            Stmt::TypeAlias(alias) => self.define(variable(&alias.name), |edges| {
                edges.when(false, |edges| visitor::walk_stmt(edges, stmt));
            }),
            Stmt::Global(global) => {
                for name in &global.names {
                    if let Some(name) = self.symbol(name) {
                        self.placed.insert(name);
                        self.read.entry(name).or_default().extend(self.owner);
                    }
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
        if self.at_import && may_do_more {
            self.properties.clear();
        }
    }

    fn visit_type_params(&mut self, type_params: &ast::TypeParams) {
        self.when(false, |edges| visitor::walk_type_params(edges, type_params));
    }

    fn visit_annotation(&mut self, annotation: &Expr) {
        let around = std::mem::replace(&mut self.in_annotation, true);
        let runs = self.at_import && !self.deferred_annotations;
        if runs && !annotation.is_literal_expr() {
            self.evaluate();
        }
        self.annotation(annotation, runs);
        self.in_annotation = around;
    }

    fn visit_expr(&mut self, expr: &Expr) {
        if !is_constant(expr) {
            self.evaluate();
        }
        if let Expr::Name(name) = expr {
            if name.ctx.is_load() {
                // Whoever gets it can call it without an argument.
                if self.has_builtin_dir && name.id.as_str() == "dir" {
                    self.note_use(ANY_NAME);
                }
                self.read_name(&name.id);
                self.read_path(&[name.id.as_str().into()], false);
            } else if self.at_import {
                self.properties.remove(name.id.as_str());
            }
            return;
        }
        match expr {
            Expr::Named(_) => self.hold(None),
            // Without an argument it lists the names of the module, in its body.
            Expr::Call(call)
                if (call.func.as_name_expr()).is_some_and(|func| func.id.as_str() == "dir") =>
            {
                if call.arguments.is_empty() {
                    self.note_use(ANY_NAME);
                }
                self.read_name("dir");
                return self.visit_arguments(&call.arguments);
            }
            // An annotation in a string names what it would name without the quotes, but the
            // compiler mangles nothing in it.
            Expr::StringLiteral(text) if self.in_annotation => {
                let words = text.value.to_str();
                let words = words.split(|c: char| c != '_' && !c.is_alphanumeric());
                let class = self.class.take();
                self.when(false, |edges| words.for_each(|word| edges.read_name(word)));
                self.class = class;
            }
            _ => {}
        }
        if !self.visit_attributes(expr) {
            visitor::walk_expr(self, expr);
        }
    }

    fn visit_alias(&mut self, alias: &ast::Alias) {
        if self.own_imports.contains(&alias.range.start().to_u32()) {
            self.read_name(&alias.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze_module, semantic_fingerprint};
    use heki_ast::parse_module;
    use heki_env::PythonVersion;

    /// The parts of the module `pkg.mod` with this source on Python `version`.
    fn parts_on(source: &str, version: PythonVersion) -> ModuleFingerprints {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(version);
        let model = analyze_module(&module, source, profile);
        let identity = ModuleIdentity {
            name: "pkg.mod",
            is_package: false,
            root_is_package: false,
        };
        module_fingerprints(&module, source, &model, identity, profile)
    }

    fn parts(source: &str) -> ModuleFingerprints {
        parts_on(source, PythonVersion::PY315)
    }

    /// Whether the import and the symbols are the same in both.
    fn run_alike(a: &ModuleFingerprints, b: &ModuleFingerprints) -> bool {
        let edges = a.symbol_edges == b.symbol_edges && a.init_edges == b.init_edges;
        changed(a, b).is_empty() && edges && a.intra_module_is_open == b.intra_module_is_open
    }

    /// The names whose hash differs, `import` for that of the import.
    fn changed(a: &ModuleFingerprints, b: &ModuleFingerprints) -> Vec<String> {
        let names: BTreeMap<&String, ()> = (a.symbol_fps.keys().chain(b.symbol_fps.keys()))
            .map(|name| (name, ()))
            .collect();
        let symbols = names
            .into_keys()
            .filter(|name| a.symbol_fps.get(*name) != b.symbol_fps.get(*name));
        let import = (a.module_init_fp != b.module_init_fp).then(|| "import".to_owned());
        import.into_iter().chain(symbols.cloned()).collect()
    }

    /// The symbols that the import leads to.
    fn at_import(parts: &ModuleFingerprints) -> String {
        let mut symbols: Vec<&str> = parts
            .init_edges
            .iter()
            .map(|edge| edge.symbol.as_str())
            .collect();
        symbols.dedup();
        symbols.join(" ")
    }

    #[test]
    fn an_edit_changes_the_hash_of_the_code_it_is_in() {
        let source = "\
import a
def plain(x, y=1): return x
def computed(x=a.b): return x
def used(): return 1
X = used()
class Plain:
    y = 1
    @property
    def m(self): return 1
class Based(a.C):
    y = 2
    def m(self): return 2
if a:
    def either(): return 3
else:
    def either(): return 4
if __name__ == '__main__':
    print(5)
";
        for (from, to, expected) in [
            // Bodies.
            ("return x\ndef computed", "return y\ndef computed", "plain"),
            ("a.b): return x", "a.b): return 2", "computed"),
            ("used(): return 1", "used(): return 2", "used"),
            ("self): return 1", "self): return 0", "Plain"),
            ("self): return 2", "self): return 0", "Based"),
            ("return 3", "return 0", "either"),
            ("print(5)", "print(6)", "__main__"),
            // Definitions that evaluate only constants, whole.
            ("plain(x, y=1)", "plain(x, y=2)", "plain"),
            ("y = 1", "y = 3", "Plain"),
            ("    @property\n", "", "Plain"),
            ("def plain(", "def new(): pass\ndef plain(", "new"),
            (
                "X = used()\n",
                "X = used()\nclass New: x = [()], -1, {}\n",
                "New",
            ),
            // What the import runs.
            ("import a", "import a, b", "import"),
            ("computed(x=a.b)", "computed(x=a.c)", "import"),
            ("used():", "used(x=1):", "import"),
            ("X = used()", "X = used(1)", "import"),
            ("y = 2", "y = 3", "import"),
            ("def m(self): return 2", "def m(this): return 2", "import"),
            ("if a:", "if b:", "import"),
            // Neither.
            ("import a", "\n'''doc'''\nimport a # why", ""),
            ("return 3", "'''doc'''; return 3", ""),
        ] {
            let edited = source.replacen(from, to, 1);
            assert_ne!(edited, source, "{from:?}");
            let changed = changed(&parts(source), &parts(&edited));
            assert_eq!(changed.join(" "), expected, "{from:?} to {to:?}");
        }
    }

    #[test]
    fn the_import_leads_to_the_code_it_runs_or_hands_on() {
        let f = "def f(): pass\n";
        for (rest, expected) in [
            ("X = f()", "f"),
            ("X = [f]", "f"),
            ("X = lambda: f", "f"),
            ("X = [y for y in f]", "f"),
            ("X += f", "f"),
            ("for x in y: f()", "f"),
            ("def g(x=f): pass", "f"),
            ("class C: x = f()", "C f"),
            ("class C(f): pass", "C f"),
            ("class C(metaclass=M): pass", "C"),
            ("class C(): pass", ""),
            // The body of a class runs, and can call what it has defined.
            ("class C:\n    def m(): pass\n    m()", "C"),
            ("class C:\n    def m(): pass\n    n = m", "C"),
            ("class C:\n    class D: pass\n    x: D() = 1", "C"),
            ("class C:\n    def __m(): pass\n    X = __m()", "C"),
            ("class C:\n    class __D: pass\n    __D()", "C"),
            ("class C:\n    def m(self): m()", ""),
            // Python hands the class to the objects it holds.
            ("class C: x = d()", "C"),
            ("class C: x: int = d", "C"),
            ("class C: x, y = z", "C"),
            ("class C: x, y = 1, d()", "C"),
            ("class C: print(x := d())", "C"),
            ("class C:\n    with d as x: pass", "C"),
            ("class C:\n    from m import d", "C"),
            ("class C: x = 'a', [1], {2: -3}, lambda: 4", ""),
            ("class C:\n    x = -1\n    y = {1}\n    z = lambda: 1", ""),
            ("class D: pass\nclass C: x = [D]", "D"),
            ("class C:\n    if x: y = 1", ""),
            ("@d\nclass C: pass", "C"),
            ("@d\ndef g(): pass", "g"),
            ("@f\ndef g(): pass", "f g"),
            ("class C:\n    @d\n    def m(self): pass", "C"),
            ("class C:\n    class D(B): pass", "C"),
            ("def g(): f()", ""),
            ("class C:\n    def m(self): f()", ""),
            ("if __name__ == '__main__': f()", ""),
            // Builtin decorators do not call what they decorate.
            ("class C:\n    @staticmethod\n    def m(): pass", ""),
            (
                "class C:\n    @property\n    def m(self): pass\n    @m.setter\n    def m(self, x): pass",
                "",
            ),
            (
                "class C:\n    @staticmethod\n    def m(): pass\n    @m.setter\n    def m(self, x): pass",
                "C",
            ),
            (
                "class C:\n    @property\n    def m(self): pass\n    @m.other\n    def m(self, x): pass",
                "C",
            ),
            (
                "class C:\n    @property\n    def m(self): pass\n    m = 1\n    @m.setter\n    def m(self, x): pass",
                "C",
            ),
            (
                "class C:\n    @property\n    def m(self): pass\n    class m: pass\n    @m.setter\n    def m(self, x): pass",
                "C",
            ),
            (
                "class C:\n    if x:\n        @property\n        def m(self): pass\n    @m.setter\n    def m(self, x): pass",
                "C",
            ),
            (
                "class C:\n    @property\n    def m(self): m = 1\n    x = 1\n    @m.setter\n    def m(self, x): pass",
                "",
            ),
            (
                "property = d\nclass C:\n    @property\n    def m(): pass",
                "C",
            ),
            (
                "from m import *\nclass C:\n    @property\n    def m(): pass",
                "C",
            ),
            // An annotation loads the class, and calls what is called in it.
            ("def g(x: f, y: 'f' = 1): pass", ""),
            ("x: list[f, [f]] = 1", ""),
            ("import typing as t\nx: t.Callable[[f], 'f'] = 1", ""),
            // A type of another module may call what it gets, and so may its operator.
            ("import m\ndef g(x: m.X[f]): pass", "f"),
            ("def g() -> f | int: pass", "f"),
            ("def g(x: list[f()]): pass", "f"),
            ("def g(x: f[int]): pass", "f"),
            (
                "from __future__ import annotations\ndef g(x: list[f()]): pass",
                "",
            ),
            ("def g[T: f](): pass", ""),
            ("type X = f", ""),
        ] {
            let source = match rest.strip_prefix("from __future__ import annotations\n") {
                Some(rest) => format!("from __future__ import annotations\n{f}{rest}\n"),
                None => format!("{f}{rest}\n"),
            };
            let parts = parts_on(&source, PythonVersion::PY313);
            assert_eq!(at_import(&parts), expected, "{rest}");
            assert!(!parts.intra_module_is_open, "{rest}");
        }
        let deferred = parts(&format!("{f}def g(x: list[f()]): pass\n"));
        assert_eq!(at_import(&deferred), "");
    }

    #[test]
    fn an_edge_of_the_import_tells_what_gets_the_symbol() {
        let source = "\
import a.b, c as d
from u import v
from e.f import g
from . import h
from i import j
from k import j
@a.b.x
@d.y(1)
@g
@h.z
@j
@other
@v
@(lambda f: f)
def f(): pass
class C(ValueError, g[int], metaclass=d.M, key=1): pass
class D(*g, **d): pass
class E:
    @property
    @g
    def m(self): pass
def other(): pass
f
";
        let edges: Vec<String> = (parts(source).init_edges.iter())
            .map(|edge| match &edge.by {
                InitUse::Read => edge.symbol.clone(),
                InitUse::HandedTo(to) => {
                    format!("{} to {}", edge.symbol, to.as_deref().unwrap_or("?"))
                }
            })
            .collect();
        let expected = [
            "C to builtins.ValueError",
            "C to c.M",
            "C to e.f.g",
            "D to ?",
            "E to e.f.g",
            "f",
            "f to ?",
            "f to a.b.x",
            "f to c.y",
            "f to e.f.g",
            "f to pkg.h.z",
            "f to u.v",
            "other",
        ];
        assert_eq!(edges, expected);
        // The name of a clause that never runs, and names of the longest and of one more byte.
        let long = "m".repeat(LONGEST_NAME - 2);
        for (source, to) in [
            (
                "from a import f\nif TYPE_CHECKING: from b import f\n@f\n",
                "a.f",
            ),
            (
                &*format!("from {long} import f\n@f\n"),
                &*format!("{long}.f"),
            ),
            (&*format!("from {long}m import f\n@f\n"), "?"),
            (&*format!("from {long} import f\n@f.g\n"), "?"),
            ("@print\n", "builtins.print"),
            ("from a import *\nfrom b import f\n@f\n", "b.f"),
            ("from b import f\nfrom a import *\n@f\n", "?"),
            ("from a import *\n@print\n", "?"),
        ] {
            let source = format!("TYPE_CHECKING = False\n{source}def g(): pass\n");
            let edges = parts(&source).init_edges;
            let told: Vec<&InitUse> = edges.iter().map(|edge| &edge.by).collect();
            let to = (to != "?").then(|| to.to_owned());
            assert_eq!(told, [&InitUse::HandedTo(to)], "{source}");
        }
    }

    #[test]
    fn a_caller_can_leave_out_what_does_not_run_a_symbol() {
        let of = |body: &str| {
            let mut parts = parts(&format!(
                "import m\n@m.mark\ndef f(): {body}\ndef g(): pass\n"
            ));
            parts
                .init_edges
                .retain(|edge| edge.by != InitUse::HandedTo(Some("m.mark".to_owned())));
            parts
        };
        let (a, b) = (of("return 1"), of("return 2"));
        assert!(a.same_for(&b, ["g"]));
        assert!(!a.same_for(&b, ["f"]));
    }

    #[test]
    fn a_symbol_leads_to_what_its_code_names() {
        for (rest, expected) in [
            ("def g(): f()", "g: f"),
            ("def g(): g()", ""),
            ("def g(x=f): pass", "g: f"),
            ("def g(x: 'list[f]'): pass", "g: f"),
            ("def g(x: f | None): pass", "g: f"),
            ("def _f(): pass\ndef g(x: '_' 'f()'): pass", "g: _f"),
            ("def g(x: int = 'f') -> f: pass", "g: f"),
            ("def g():\n    def h(): f()", "g: f"),
            ("def g():\n    class D(f): pass", "g: f"),
            ("def g(f): f()", "g: f"),
            (
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING: from m import h\nelse:\n    def h(): f()\ndef g(): h()",
                "g: h, h: f",
            ),
            (
                "@property\ndef p(x): f()\n@p.setter\ndef g(x): pass",
                "g: p, p: f",
            ),
            ("def g(x): x.f()", ""),
            ("def g(): X", ""),
            ("@f\ndef g(): pass", "g: f"),
            ("class C(f): pass", "C: f"),
            ("class C:\n    def f(self): f()", "C: f"),
            ("class C:\n    x: f", "C: f"),
            ("def g[T: f](): pass", "g: f"),
            ("class C[T: f]: pass", "C: f"),
            ("type g = f", "g: f"),
            ("g: f = 1", "__annotate__: g, __annotations__: g, g: f"),
            ("x: int\ndef g(): __annotations__", "g: __annotations__"),
            (
                "import pkg.mod as me\nx: f\ndef g(): me.__annotations__",
                "__annotate__: x, __annotations__: x, g: __annotations__, x: f",
            ),
            (
                "class C:\n    def m(self):\n        global __a\n        def __a(): pass",
                "_C__a: C",
            ),
            ("if __name__ == '__main__': f()", "__main__: f"),
            (
                "def g():\n    global X\n    X = 1\ndef h(): X",
                "X: g, h: X",
            ),
            ("def g():\n    global X\n    X += 1", "X: g, g: X"),
            (
                "def _C__f(): pass\nclass C:\n    def g(self): __f()",
                "C: _C__f",
            ),
            // The compiler mangles no name in quotes.
            (
                "def __f(): pass\nclass C:\n    def g(self) -> '__f()': pass",
                "C: __f",
            ),
            ("def g(x): getattr(x, 'f')", ""),
            ("def g(): getattr(X.f, 'f', f)", "g: f"),
            ("import pkg.mod as me\ndef g(): getattr(me, 'f').x", "g: f"),
            ("import pkg\ndef g(): getattr(pkg, 'mod').f", "g: f"),
            (
                "def g():\n    from pkg.mod import f as own\n    own()",
                "g: f",
            ),
            ("def g():\n    from .mod import f as own\n    own()", "g: f"),
            (
                "import pkg.mod as me\ndef __f(): pass\nclass C:\n    def g(self): getattr(me, '__f')",
                "C: __f",
            ),
            (
                "import pkg.mod as me\ndef __f(): pass\nclass C:\n    def g(self): me.__f",
                "C: *",
            ),
        ] {
            let parts = parts(&format!("X = 1\ndef f(): pass\n{rest}\n"));
            let edges: BTreeMap<&String, &Vec<String>> = parts.symbol_edges.iter().collect();
            let edges: Vec<String> = (edges.iter())
                .map(|(name, names)| format!("{name}: {}", names.join(" ")))
                .collect();
            assert_eq!(edges.join(", "), expected, "{rest}");
        }
    }

    #[test]
    fn a_name_too_long_to_repeat_leads_to_any() {
        let long = "f".repeat(LONGEST_NAME + 1);
        let of = |value: &str| {
            parts(&format!(
                "def {long}(x=1):\n    def inner(): return {value}\ndef g(): {long}()\ndef h(): pass\n"
            ))
        };
        let (a, b) = (of("1"), of("2"));
        assert!(a.same_for(&b, ["h"]));
        assert!(!a.same_for(&b, ["g"]));
        assert!(!a.same_for(&b, [&*long]));
        assert_eq!(
            (&*a.symbol_edges["g"], a.symbol_edges.len()),
            (&["*".to_owned()][..], 2)
        );
        let listed: Vec<&str> = a.functions.iter().map(|f| f.qualname.as_str()).collect();
        assert_eq!(
            (listed, a.top_level == b.top_level),
            (vec!["g", "h"], false)
        );
    }

    #[test]
    fn code_that_may_use_any_name_is_open() {
        for (source, by) in [
            ("def f(): globals()", "f"),
            ("X = dir()", "import"),
            ("X = dir(x)", ""),
            ("def f(dir): return dir", ""),
            (
                "import importlib\ndef f(): importlib.import_module(__name__).g()",
                "f",
            ),
            (
                "from importlib import import_module as load\ndef f(): load(__name__)",
                "f",
            ),
            ("def f(): __import__(x)", "f"),
            ("def f(x): return getattr(x, x)", "f"),
            ("def f(x): return getattr(x, 'y')", ""),
            ("def f(x): return getattr(x, 'y', globals)()", "f"),
            ("def f(x): return getattr(x, '__globals__')", "f"),
            ("getattr = g\ndef f(x): return getattr(x, 'y')", "f"),
            ("from x import *\ndef f(x): return getattr(x, 'y')", "f"),
            ("class C:\n    def m(self): exec('')", "C"),
            ("def f(): locals()\nX = f", "f"),
            ("def f(x): return x.__globals__", "f"),
            ("import sys\ndef f(): sys.modules[__name__]", "f"),
            ("import sys\ndef f(): sys.modules[__name__].g", "f"),
            (
                "import sys\ndef f(): getattr(sys.modules[__name__], 'g')",
                "f",
            ),
            ("import sys\ndef f(): getattr(sys, 'modules')", "f"),
            (
                "def f():\n    import sys as s\n    s.modules.get('a').b",
                "f",
            ),
            ("vars()", "import"),
            ("from sys import modules", ""),
            ("from sys import modules as m\ndef f(): m", "f"),
            ("from inspect import getmodule as g\nX = g(x)", "import"),
            ("def f():\n    import builtins as b\n    b.x", "f"),
            (
                "from typing import TYPE_CHECKING\nif TYPE_CHECKING: from sys import modules\ndef f(): modules",
                "",
            ),
            // The module as an object.
            ("def f():\n    import pkg.mod\n    g(pkg.mod)", "f"),
            ("def f():\n    import pkg.mod\n    g(pkg)", "f"),
            ("def f():\n    import pkg.mod as me\n    me.X = 1", "f"),
            ("def f():\n    from pkg import mod\n    mod.__dict__", "f"),
            ("def f():\n    from . import mod\n    mod.unknown", "f"),
            (
                "def f():\n    from . import mod\n    getattr(mod, 'unknown', None)",
                "f",
            ),
            (
                "import pkg\nfrom x import y\nimport pkg.mod as pkg",
                "import",
            ),
            (
                "def f():\n    from pkg import mod\n    mod.f.x\nimport pkg.other\npkg.other.f()",
                "",
            ),
            ("def f():\n    import sys\n    sys.path", ""),
            ("from ... import x\ndef f(): x.modules", ""),
        ] {
            let parts = parts(source);
            let mut open: Vec<&str> = (parts.symbol_edges.iter())
                .filter(|(_, names)| names.contains(&"*".to_owned()))
                .map(|(name, _)| name.as_str())
                .collect();
            if at_import(&parts) == "*" {
                open.push("import");
            }
            assert_eq!(open.join(" "), by, "{source}");
            assert_eq!(parts.intra_module_is_open, !by.is_empty(), "{source}");
        }
    }

    #[test]
    fn a_builtin_that_lists_names_is_open_where_it_is_handed_on() {
        for builtin in ["dir", "globals", "locals", "vars"] {
            let of = |more: &str| parts(&format!("d = {builtin}\n{more}names = d()\n"));
            let (a, b) = (of(""), of("def unused(): pass\n"));
            assert!(!a.same_for(&b, ["names"]), "{builtin}");
        }
        for (source, is_open) in [
            ("def f(x): return map(dir, x)", true),
            ("from m import *\ndef f(x): return map(dir, x)", true),
            ("def f(x): return dir(x)", false),
            ("def f(dir): return g(dir)", false),
            ("dir = 1\ndef f(): return g(dir)", false),
        ] {
            let parts = parts(source);
            assert_eq!(parts.intra_module_is_open, is_open, "{source}");
        }
        let own = parts("def dir(x): pass\ndef f(x): return dir(x)");
        assert_eq!(own.symbol_edges["f"], ["dir"]);
    }

    #[test]
    fn a_result_is_kept_while_the_code_behind_it_is_the_same() {
        let source = "\
import a
def leaf(): return 1
def middle(): return leaf()
def other(): return 2
def at_import(): return 3
X = at_import()
def dynamic(): return globals()
def __getattr__(name): return 4
";
        for (from, to, names, expected) in [
            ("return 2", "return 0", "middle", true),
            ("return 2", "return 0", "other", false),
            ("return 1", "return 0", "middle", false),
            ("return 1", "return 0", "leaf other", false),
            ("return 1", "return 0", "", true),
            ("return 3", "return 0", "other", false),
            ("return 2", "return 0", "middle __dict__", false),
            ("import a", "import b", "other", false),
            ("return 4", "return 0", "other", false),
            ("import a", "import a # why", "other", true),
            ("import a", "import a # why", "dynamic", false),
            ("def other(): return 2\n", "", "middle", true),
            ("def other(): return 2\n", "", "other", false),
            // A new name, and one that the code read before as something else.
            ("import a\n", "import a\ndef new(): pass\n", "middle", true),
            ("import a\n", "import a\ndef new(): pass\n", "new", false),
            ("globals()", "len()\ndef len(): pass", "dynamic", false),
        ] {
            let edited = source.replacen(from, to, 1);
            assert_ne!(edited, source, "{from:?}");
            let (a, b) = (parts(source), parts(&edited));
            assert_eq!(
                a.same_for(&b, names.split_whitespace()),
                expected,
                "{from:?} {names}"
            );
            assert_eq!(
                b.same_for(&a, names.split_whitespace()),
                expected,
                "{from:?} {names}"
            );
        }
    }

    /// The order of two statements has an effect only when the import, or a script, uses the name
    /// that one of them binds, when both bind it, or when one loads a module that may lead back.
    #[test]
    fn the_order_of_statements_counts_where_it_has_an_effect() {
        let f = "def f(): pass\n";
        for (other, same) in [
            ("X = 1\n", true),
            ("def g(): f()\n", true),
            ("def f(x): pass\n", false),
            ("f = 1\n", false),
            ("X = f\n", false),
            ("def g(): f()\ng()\n", false),
            ("import a\n", false),
            ("if x: from a import b\n", false),
            ("class C: import a\n", false),
            ("class C:\n    global f\n    f = 1\n", false),
            (
                "class D:\n    def m(self):\n        global __f\n        def __f(): pass\nclass C: pass\n",
                true,
            ),
            ("def g(): import a\n", true),
            ("def __getattr__(name): f()\n", false),
            ("def __getattr__(name): pass\n", true),
            ("if __name__ == '__main__': import a\n", false),
            ("from x import *\n", false),
            ("def g():\n    global f\n    f = 1\n", true),
            ("def g():\n    global f\n    f = 1\ng()\n", false),
            ("if __name__ == '__main__': f()\n", false),
            ("X = globals()\n", false),
        ] {
            let (before, after) = (parts(&format!("{f}{other}")), parts(&format!("{other}{f}")));
            let is_same = run_alike(&before, &after)
                || other == "X = globals()\n" && { before.module_init_fp == after.module_init_fp };
            assert_eq!(is_same, same, "{other}");
        }
    }

    /// A lazy import runs where the name is first used, which may be below the definition.
    #[test]
    fn a_lazy_import_keeps_every_definition_in_its_place() {
        let (f, use_it) = ("def f(): pass\n", "print(a.b)\n");
        for (import, same) in [("import a\n", true), ("lazy import a\n", false)] {
            let before = parts(&format!("{import}{f}{use_it}"));
            let after = parts(&format!("{import}{use_it}{f}"));
            assert_eq!(run_alike(&before, &after), same, "{import}");
        }
    }

    /// `~1.0` fails, and so do operators on other values.
    #[test]
    fn only_a_sign_before_a_number_is_a_constant() {
        for (default, expected) in [
            ("-1", "f"),
            ("+1.5", "f"),
            ("~1", "import"),
            ("not 1", "import"),
        ] {
            let (a, b) = (
                parts("def f(x=1): pass\n"),
                parts(&format!("def f(x={default}): pass\n")),
            );
            let changed = changed(&a, &b).join(" ");
            assert!(changed.starts_with(expected), "{default}: {changed}");
        }
    }

    /// `from .f import x` binds the module `f` in the package, over a function of that name.
    #[test]
    fn an_import_of_a_module_below_binds_its_name() {
        let of = |source: &str, is_package| {
            let module = parse_module(source).unwrap();
            let profile = RuntimeProfile::from(PythonVersion::PY315);
            let model = analyze_module(&module, source, profile);
            let identity = ModuleIdentity {
                name: "pkg",
                is_package,
                root_is_package: !is_package,
            };
            module_fingerprints(&module, source, &model, identity, profile)
        };
        let f = "def f(): pass\n";
        for (import, same) in [
            ("def g(): from .f import x\ng()\n", false),
            ("def g(): import pkg.f\ng()\n", false),
            ("def g(): from .h import x\ng()\n", true),
        ] {
            let (before, after) = (format!("{f}{import}"), format!("{import}{f}"));
            let (before, after) = (of(&before, true), of(&after, true));
            assert_eq!(run_alike(&before, &after), same, "{import}");
        }
        // Where the root is a package, `.` in one of its modules is that package.
        let own = of(
            &format!("from . import pkg as me\n{f}def g(): me.f()\n"),
            false,
        );
        assert_eq!(own.symbol_edges["g"], ["f"]);
    }

    #[test]
    fn an_annotation_counts_for_the_import_where_python_evaluates_it() {
        let (a, b) = ("def f(): pass\n", "def f(): pass\ndef g(x: a.b): pass\n");
        for (version, future, expected) in [
            (PythonVersion::PY313, "", "import g"),
            (
                PythonVersion::PY313,
                "from __future__ import annotations\n",
                "g",
            ),
            (PythonVersion::PY314, "", "g"),
        ] {
            let of = |source: &str| parts_on(&format!("{future}{source}"), version);
            assert_eq!(
                changed(&of(a), &of(b)).join(" "),
                expected,
                "{version:?} {future}"
            );
        }
        let constant = "def f(): pass\ndef g(x: 'a.b') -> None: pass\n";
        let of = |source: &str| parts_on(source, PythonVersion::PY313);
        assert_eq!(changed(&of(a), &of(constant)), ["g"]);
        // The class has to be there when Python evaluates the annotation.
        let class = "class C:\n    def m(self): pass\n";
        for (annotation, version, moved) in [
            ("list[C]", PythonVersion::PY313, "import"),
            ("C | None", PythonVersion::PY313, "import"),
            ("'C'", PythonVersion::PY313, ""),
            ("list[C]", PythonVersion::PY314, ""),
        ] {
            let of = |source: &str| parts_on(source, version);
            let user = format!("def g(x: {annotation}): pass\n");
            let (above, below) = (format!("{class}{user}"), format!("{user}{class}"));
            assert_eq!(
                changed(&of(&above), &of(&below)).join(" "),
                moved,
                "{annotation} {version:?}"
            );
            let edited = above.replace("self): pass", "self): return 1");
            assert_eq!(changed(&of(&above), &of(&edited)), ["C"], "{annotation}");
        }
    }

    #[test]
    fn the_parts_are_equal_where_the_whole_hash_is() {
        let source = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    from a import b
def f(x: 'b'):
    '''doc'''
    return '''a
b'''
class C(f):
    '''doc'''
    pass
";
        let other = "\
from typing import TYPE_CHECKING
def f(x: \"b\"): return 'a\\nb' # why
class C(f): pass
";
        let hashes = |source: &str| {
            let parts = parts(source);
            let of = |f: &FunctionFingerprint| (f.qualname.clone(), f.signature);
            let functions: Vec<_> = parts.functions.iter().map(of).collect();
            (parts.module, functions)
        };
        assert!(run_alike(&parts(source), &parts(other)));
        assert_eq!(hashes(source), hashes(other));
        assert_eq!(parts(source), parts(&source.replace('\n', "\r\n")));
        let whole = |source: &str| {
            let module = parse_module(source).unwrap();
            let model = analyze_module(&module, source, RuntimeProfile::from(PythonVersion::PY315));
            semantic_fingerprint(&module, source, &model)
        };
        assert_eq!(whole(source), whole(other));
        assert_eq!(whole(source), parts(source).module);
    }

    #[test]
    fn the_parts_are_read_back_as_they_were_written() {
        let parts = parts("def f(): g()\ndef g(): globals()\nX = f()\n");
        let written = serde_json::to_string(&parts).unwrap();
        let read: ModuleFingerprints = serde_json::from_str(&written).unwrap();
        assert_eq!(read, parts);
    }
}
