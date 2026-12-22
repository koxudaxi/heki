//! What the project's modules offer the code that imports them, as the typing specification
//! reads a library's interface ("Library interface", PEP 8 "Public and internal interfaces"):
//! the names a module's `__all__` lists ([`exported_names`]), or else the names it defines and
//! re-exports ([`exported`]), and the project functions and classes those names reach
//! ([`public_paths`]).

use super::{
    Asker, KeyKind, LazyListing, ModuleDecls, ProjectDecls, Search, StarBinding, Symbol, aliases_of,
};
use crate::ModuleInput;
use heki_ir::walk::{Answer, Budget, FnShape, Visit, reach};
use heki_ir::{BinOpKind, BuiltinKind, Change, InstKind, IrFunction, LastBindings, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Most names [`exported_names`] reads from an `__all__`: each name a star import of the module
/// binds is looked up in the list. Literal `__all__` lists of real packages hold up to about 900.
const MAX_EXPORTS: usize = 4096;

/// The owner of the walk over the modules star imports reach ([`exported`]).
const STAR_OWNER: &str = "heki_effect::resolver::public::star_names";

/// The owner of the walk over the classes an exported class reaches ([`class_paths`]).
const CLASS_OWNER: &str = "heki_effect::resolver::public::class_paths";

/// The owner of the walk over the modules whose `__all__` another adds ([`listed`]).
const ALL_FROM_OWNER: &str = "heki_effect::resolver::public::listed";

/// [`ModuleDecls::all_from`]: an `__all__` the module body builds from other modules' `__all__`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllFrom {
    /// The names the module lists itself.
    pub names: Box<[String]>,
    /// The modules whose `__all__` it adds, by their full names.
    pub modules: Box<[String]>,
}

/// What the module's `__all__` holds, when the module body binds it on every path that finishes
/// it ([`LastBindings::always_runs`]: where it stays unbound, a star import binds every public
/// name) to a tuple of string literals ([`heki_ir::ModuleConstants::str_tuples`]), or to a list
/// of them nothing changes: the module body uses the list only to bind `__all__`
/// ([`binds_only`]), and no code of the module changes it
/// ([`heki_ir::ModuleConstants::tables`]); or when the body builds it in the forms the typing
/// specification lists ([`built_names`]). Past [`MAX_EXPORTS`] names the star import is open.
pub(crate) fn exported_names<'i>(input: &ModuleInput<'i>) -> Option<Listed<'i>> {
    let literal = literal_names(input).map(|names| Listed {
        names: names.into_vec(),
        modules: Vec::new(),
    });
    literal.or_else(|| built_names(input))
}

/// What [`exported_names`] reads of an `__all__`.
pub(crate) struct Listed<'i> {
    /// The names the module lists itself.
    names: Vec<String>,
    /// The globals naming the modules whose `__all__` it adds.
    modules: Vec<&'i str>,
}

impl Listed<'_> {
    /// The names the `__all__` lists, unless it adds other modules' names.
    pub(crate) fn own(self) -> Option<Box<[String]>> {
        self.modules
            .is_empty()
            .then(|| self.names.into_boxed_slice())
    }

    /// [`ModuleDecls::exports`] and [`ModuleDecls::all_from`], with `imports` the module's runtime
    /// imports, which name the modules whose `__all__` it adds.
    pub(crate) fn split(
        self,
        imports: &BTreeMap<String, String>,
    ) -> (Option<Box<[String]>>, Option<Box<AllFrom>>) {
        if self.modules.is_empty() {
            return (Some(self.names.into_boxed_slice()), None);
        }
        let modules: Option<Box<[String]>> = (self.modules.iter())
            .map(|global| imports.get(*global).cloned())
            .collect();
        let all_from = modules.map(|modules| {
            Box::new(AllFrom {
                names: self.names.into_boxed_slice(),
                modules,
            })
        });
        (None, all_from)
    }
}

/// The names of an `__all__` the module body binds once to a tuple or list of string literals
/// that nothing changes ([`exported_names`]).
fn literal_names(input: &ModuleInput<'_>) -> Option<Box<[String]>> {
    let constants = &input.ir.constants;
    let tuple = constants.str_tuples.get("__all__");
    if tuple.is_none() && !constants.tables.contains("__all__") {
        return None;
    }
    let body = input.ir.functions.iter().find(|f| f.is_module_body)?;
    let shape = FnShape::new(body);
    let (block, value) = body.blocks.iter().find_map(|b| {
        b.insts.iter().find_map(|inst| match &inst.kind {
            InstKind::StoreGlobal { name, value } if name == "__all__" => Some((b.id, *value)),
            _ => None,
        })
    })?;
    if !LastBindings::of(&shape).always_runs(&shape, block) {
        return None;
    }
    if let Some(names) = tuple {
        return (names.len() <= MAX_EXPORTS).then(|| names.iter().map(|n| n.to_string()).collect());
    }
    let list = shape.copy_root(value);
    let names = literal_display(&shape, list)?;
    binds_only(body, list, "__all__").then_some(names.into_boxed_slice())
}

/// The string literals of the list or tuple display `v`, in order: `None` for anything else, a
/// starred item (`[*base.__all__, "name"]`, which lists what it unpacks) among them, and past
/// [`MAX_EXPORTS`] items.
fn literal_display(shape: &FnShape<'_>, v: VarId) -> Option<Vec<String>> {
    let Some(InstKind::AllocBuiltin {
        kind: BuiltinKind::List | BuiltinKind::Tuple,
        elems,
        ..
    }) = shape.inst(v).map(|i| &i.kind)
    else {
        return None;
    };
    if elems.len() > MAX_EXPORTS || (0..elems.len()).any(|i| shape.f.is_starred(v, i)) {
        return None;
    }
    elems
        .iter()
        .map(|e| shape.str_const(shape.copy_root(*e)).map(str::to_owned))
        .collect()
}

/// How many instructions and phis of a function read each value, through copies.
fn readers(body: &IrFunction, shape: &FnShape<'_>) -> FxHashMap<VarId, u32> {
    let mut counts: FxHashMap<VarId, u32> = FxHashMap::default();
    let mut roots: Vec<VarId> = Vec::new();
    for block in &body.blocks {
        for phi in &block.phis {
            roots.clear();
            roots.extend(phi.incoming.iter().map(|(_, v)| shape.copy_root(*v)));
            roots.sort_unstable();
            roots.dedup();
            for root in &roots {
                *counts.entry(*root).or_default() += 1;
            }
        }
        for inst in block.insts.iter() {
            if matches!(inst.kind, InstKind::Copy { .. }) {
                continue;
            }
            roots.clear();
            roots.extend(inst.kind.operands().into_iter().map(|v| shape.copy_root(v)));
            roots.sort_unstable();
            roots.dedup();
            for root in &roots {
                *counts.entry(*root).or_default() += 1;
            }
        }
    }
    counts
}

/// The string literals of the display `v` when one statement alone reads it, `readers` counting
/// them ([`literal_display`]): a list bound to a name may change before the statement adds it
/// (`names.append(n)`).
fn own_display(
    shape: &FnShape<'_>,
    readers: &FxHashMap<VarId, u32>,
    v: VarId,
) -> Option<Vec<String>> {
    let v = shape.copy_root(v);
    (readers.get(&v) == Some(&1))
        .then(|| literal_display(shape, v))
        .flatten()
}

/// The global naming the module whose `__all__` the value `v` reads (`_core.__all__`, after
/// `import _core` or `from . import _core`), `imported` holding the global the module body binds
/// to each import.
fn module_all<'b>(
    shape: &FnShape<'_>,
    imported: &FxHashMap<VarId, &'b str>,
    v: VarId,
) -> Option<&'b str> {
    let Some(InstKind::AttrLoad { obj, attr, .. }) =
        shape.inst(shape.copy_root(v)).map(|i| &i.kind)
    else {
        return None;
    };
    (attr == "__all__")
        .then(|| imported.get(&shape.copy_root(*obj)).copied())
        .flatten()
}

/// Whether the module body `body` uses the list `list` only to bind the global `name`: no
/// instruction but a copy and the store reads it or a copy of it (`__all__.append(n)` changes
/// what the binding holds).
fn binds_only(body: &IrFunction, list: VarId, name: &str) -> bool {
    let held = aliases_of(body, [list]);
    (body.blocks.iter().flat_map(|b| &b.insts)).all(|inst| match &inst.kind {
        InstKind::Copy { .. } => true,
        InstKind::StoreGlobal { name: n, .. } if n == name => true,
        kind => !kind.operands().iter().any(|v| held.contains(v)),
    })
}

/// One statement of the module body building `__all__` ([`built_names`]).
enum Building<'i> {
    /// `__all__ = ...`, with the value stored.
    Bind(VarId),
    /// `__all__.method(args)`.
    Call(&'i str, &'i [VarId]),
}

/// The names `__all__` holds once the module body has run, when the body builds it in the forms
/// the typing specification lists: bound to a list or tuple display of string literals, then
/// changed by `+=` of such a display or of another module's `__all__`, `.extend` of one, and
/// `.append` or `.remove` of a string literal (`.remove` before any other module's names are
/// added), each display read by nothing else ([`own_display`]). Each such statement runs on
/// every path that finishes the body ([`LastBindings::always_runs`]), so they run in the order
/// of the body; the body reads `__all__`, or the list it binds, for nothing else, and no other
/// code of the module binds, deletes, or changes it. `None` for any other form, which may list
/// any names.
fn built_names<'i>(input: &ModuleInput<'i>) -> Option<Listed<'i>> {
    let ir = input.ir;
    if ir.constants.dynamic {
        return None;
    }
    let body = ir.function(ir.module_fn);
    let elsewhere = (ir.functions.iter())
        .filter(|f| f.id != ir.module_fn)
        .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        .any(|inst| match &inst.kind {
            InstKind::StoreGlobal { name, .. } | InstKind::Delete { name, .. } => name == "__all__",
            _ => false,
        });
    let all: FxHashSet<&str> = FxHashSet::from_iter(["__all__"]);
    let grown = heki_ir::grown_by_functions(
        &ir.functions,
        ir.module_fn,
        &ir.constants,
        &all,
        Change::Contents,
    );
    if elsewhere || !grown.is_empty() {
        return None;
    }
    let shape = FnShape::new(body);
    // The body reads `__all__` through a load of the global, or, as a name of its own scope,
    // through the value it last stored.
    let reads: FxHashSet<VarId> = (body.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|inst| match &inst.kind {
            InstKind::LoadGlobal { dst, name, .. } if name == "__all__" => Some(*dst),
            InstKind::StoreGlobal { name, value } if name == "__all__" => {
                Some(shape.copy_root(*value))
            }
            _ => None,
        })
        .collect();
    let reads_all = |v: &VarId| reads.contains(&shape.copy_root(*v));
    let last = LastBindings::of(&shape);
    let readers = readers(body, &shape);
    let imported: FxHashMap<VarId, &str> = (body.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|inst| match &inst.kind {
            InstKind::StoreGlobal { name, value } => {
                let value = shape.copy_root(*value);
                matches!(
                    shape.inst(value).map(|i| &i.kind),
                    Some(InstKind::Import { .. })
                )
                .then_some((value, name.as_str()))
            }
            _ => None,
        })
        .collect();
    // A display of string literals, or another module's `__all__`, added to `__all__`.
    let added = |v: VarId, built: &mut Listed<'i>| -> Option<()> {
        match own_display(&shape, &readers, v) {
            Some(listed) => built.names.extend(listed),
            None => built.modules.push(module_all(&shape, &imported, v)?),
        }
        Some(())
    };
    let mut names: Option<Listed<'i>> = None;
    for &b in shape.rpo() {
        for inst in &body.block(b).insts {
            let step = match &inst.kind {
                InstKind::StoreGlobal { name, value } if name == "__all__" => {
                    Building::Bind(*value)
                }
                InstKind::Delete { name, .. } if name == "__all__" => return None,
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if reads_all(recv) && kwargs.is_empty() => Building::Call(method, args),
                InstKind::Copy { .. } => continue,
                // Read where the store binding it checks it (`__all__ += [...]`).
                InstKind::BinOp {
                    op: BinOpKind::Add,
                    in_place: true,
                    lhs,
                    rhs,
                    ..
                } if reads_all(lhs) && !reads_all(rhs) => continue,
                kind if kind.operands().iter().any(reads_all) => return None,
                _ => continue,
            };
            if !last.always_runs(&shape, b) {
                return None;
            }
            match step {
                Building::Bind(value) => {
                    let value = shape.copy_root(value);
                    names = match shape.inst(value).map(|i| &i.kind) {
                        Some(InstKind::BinOp {
                            op: BinOpKind::Add,
                            in_place: true,
                            lhs,
                            rhs,
                            ..
                        }) if reads_all(lhs) => {
                            let mut listed = names?;
                            added(*rhs, &mut listed)?;
                            Some(listed)
                        }
                        _ => Some(Listed {
                            names: literal_display(&shape, value)?,
                            modules: Vec::new(),
                        }),
                    };
                    names.as_ref()?;
                }
                Building::Call(method, args) => {
                    let listed = names.as_mut()?;
                    let arg = |i: usize| args.get(i).map(|a| shape.copy_root(*a));
                    match (method, args.len()) {
                        ("append", 1) => listed.names.push(shape.str_const(arg(0)?)?.to_owned()),
                        ("extend", 1) => added(args[0], listed)?,
                        ("remove", 1) if listed.modules.is_empty() => {
                            let name = shape.str_const(arg(0)?)?;
                            let at = listed.names.iter().position(|n| n == name)?;
                            listed.names.remove(at);
                        }
                        _ => return None,
                    }
                }
            }
        }
    }
    names.filter(|n| n.names.len() <= MAX_EXPORTS)
}

/// Whether code outside the project may import the module `m` as part of the project's
/// interface: no part of its dotted name starts with an underscore (`pkg._impl`, `pkg.__main__`),
/// and it is no test module.
pub(crate) fn public_module(m: &ModuleDecls) -> bool {
    !m.test_module && !m.module_name.split('.').any(|part| part.starts_with('_'))
}

/// Whether `name` is a public name of a module: it does not start with an underscore. The
/// module's own dunder names (`__all__`, `__getattr__`, `__version__`) are protocol, never
/// interface.
fn public_name(name: &str) -> bool {
    !name.starts_with('_')
}

/// Whether `name` is a public member of a class: it does not start with an underscore, or it is
/// a special method (`__init__`, `__call__`), which Python calls on the class's users' behalf.
fn public_member(name: &str) -> bool {
    !name.starts_with('_') || (name.len() > 4 && name.starts_with("__") && name.ends_with("__"))
}

/// Whether the module publishes the members of an enumeration as globals no statement names, by
/// `enum.global_enum` (or a backport of the name), which binds them in the module defining the
/// class it gets, or by `IntEnum._convert_(name, __name__, ...)`, in the module it names.
pub(super) fn publishes_members(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    imports: &FxHashMap<heki_ast::Span, String>,
) -> bool {
    let last = |text: &str| text.rsplit('.').next() == Some("global_enum");
    let renamed = imports.values().any(|target| last(target));
    let publishes = |text: &str| {
        last(text) || (renamed && decls.resolve_dotted(text, false).is_some_and(|t| last(&t)))
    };
    let own = |f: &IrFunction, args: &[VarId]| {
        let path = |v| super::sentinels::named_path(input, (&FnShape::new(f), imports), decls, v);
        let name = &decls.module_name;
        let of_module = |p: String| decls.classes.keys().any(|c| p == format!("{name}.{c}"));
        (args.first()).is_some_and(|v| path(*v).is_none_or(of_module))
    };
    let own_name = |f: &IrFunction, v: VarId| {
        let shape = FnShape::new(f);
        let read = shape.inst(shape.copy_root(v)).map(|i| &i.kind);
        matches!(read, Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. })
            if name == "__name__")
    };
    input.ir.functions.iter().any(|f| {
        let mut insts = f.blocks.iter().flat_map(|b| &b.insts);
        let decorates = |d: &String| publishes(super::decorator_parts(d).0);
        (f.is_class_body && f.decorators.iter().any(decorates))
            || insts.any(|i| match &i.kind {
                InstKind::Call { callee, args, .. } => publishes(callee) && own(f, args),
                InstKind::MethodCall { method, .. } if method == "_convert_" => {
                    i.kind.operands().into_iter().any(|v| own_name(f, v))
                }
                InstKind::MethodCall { method, args, .. } => last(method) && own(f, args),
                _ => false,
            })
    })
}

/// What a public module exports ([`ProjectDecls::public_module`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicModule {
    /// The public names it exports, sorted.
    pub names: Vec<String>,
    /// heki knows every name the module may export: it reads the module's `__all__`, which no
    /// code changes through the module object ([`ProjectDecls::listing_changed`]), or the
    /// module binds none, binds no global its statements do not name
    /// ([`ModuleDecls::binds_unnamed`]), star-imports only project modules it knows the same of,
    /// and has no `__getattr__` that may serve a name heki does not know
    /// ([`super::LazyListing::closed`]).
    pub decided: bool,
}

/// The public names the module `m` exports: those its `__all__` lists, when heki reads it
/// ([`listed`]); else the module's own
/// classes, functions, and other globals, the imports it re-exports
/// ([`ModuleDecls::reexports`]), or every import when its `__all__` lists the namespace
/// ([`ModuleDecls::namespace_all`]), what its star imports bind, and the names its
/// `__getattr__` serves. A plain import is the module's own business:
/// the typing specification makes it private.
pub(crate) fn exported(project: &ProjectDecls, m: &ModuleDecls) -> PublicModule {
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Some(all) = listed(project, m) {
        names.extend(all.names.into_iter().filter(|n| public_name(n)));
        return PublicModule {
            names: names.into_iter().collect(),
            decided: all.fixed,
        };
    }
    let imports = (m.imports.keys()).filter(|_| m.namespace_all);
    names.extend(
        own_globals(m)
            .chain(&m.reexports)
            .chain(imports)
            .filter(|n| public_name(n))
            .cloned(),
    );
    names.extend(hook_names(m).filter(|n| public_name(n)).cloned());
    let stars_known = star_names(project, m, &mut names);
    PublicModule {
        names: names.into_iter().collect(),
        decided: stars_known && names_known(project, m),
    }
}

/// The names the module `m` binds itself, also through its own module object, its imports left
/// out.
fn own_globals(m: &ModuleDecls) -> impl Iterator<Item = &String> {
    let top = |q: &&String| !q.contains('.') && !m.deleted_names.contains(*q);
    let stored = (m.stores_elsewhere.as_deref()).map(|s| &s.unnamed_stores.own_globals);
    (m.classes.keys().filter(top))
        .chain(m.functions.keys().filter(top))
        .chain(m.aliases.keys().filter(|n| !m.deleted_names.contains(*n)))
        .chain(m.unknown_globals.iter().filter(|n| m.binds_at_end(n)))
        .chain(stored.into_iter().flatten())
}

/// The names heki knows the `__getattr__` of the module `m` serves.
fn hook_names(m: &ModuleDecls) -> impl Iterator<Item = &String> {
    let served = (m.getattr_exports.iter()).flat_map(|g| g.served.keys());
    served.chain((m.lazy_listing.iter()).flat_map(|l| l.served.iter()))
}

/// Whether heki knows every name the module `m` exports without an `__all__`, its star imports
/// aside ([`PublicModule::decided`]).
fn names_known(project: &ProjectDecls, m: &ModuleDecls) -> bool {
    // An `__all__` its `__getattr__` serves is one heki reads only as the namespace's names.
    let all_read = m.namespace_all || !(m.binds("__all__") || m.hook_all);
    all_read && namespace_known(project, m) && !project.binds_unnamed_global(m)
}

/// Whether heki knows every name the statements of the module `m` bind and its `__getattr__`
/// serves, its star imports aside.
fn namespace_known(project: &ProjectDecls, m: &ModuleDecls) -> bool {
    let hook_closed = !m.binds("__getattr__")
        || (m.lazy_listing.as_ref()).is_some_and(|l| l.closed && hook_fixed(project, m, l));
    !m.unread && !m.binds_unnamed && hook_closed
}

/// Whether no other module changes which names the `__getattr__` of `m` serves, listed by
/// `listing`. One may change the table the hook reads (`pkg._LAZY["fetch"] = path`), also through
/// another name of it. What it does with a value the hook returns decides no name.
pub(super) fn hook_fixed(project: &ProjectDecls, m: &ModuleDecls, listing: &LazyListing) -> bool {
    listing.globals.iter().all(|global| {
        let name = global.rsplit('.').next().unwrap_or(global);
        // A module whose hook keeps what it serves has its tables only for the hook.
        match (m.table_or_keys(name)).or_else(|| m.hook_cache_tables.get(name)) {
            Some(_) => !project.table_changed_elsewhere(m, global, true, Asker::Production),
            None => !project.rebound_elsewhere(global, Asker::Production),
        }
    })
}

impl ProjectDecls {
    /// Whether `package` may bind `__getattr__` at run time (directly or through a star import
    /// that resolves to binding `__getattr__` or cannot be closed) and is not proven to reject
    /// `name`, so `from package import name` or `package.name` may return a hook value instead
    /// of loading a submodule.
    pub fn package_hook_may_serve(&self, package: &str, name: &str) -> bool {
        let Some(m) = self.module(package) else {
            return false;
        };
        if !m.binds("__getattr__")
            && matches!(self.star_binding(m, "__getattr__"), StarBinding::Unbound)
        {
            return false;
        }
        self.read(|k| k.note(KeyKind::GrownGlobal, &format!("{package}.__getattr__")));
        let proven_rejects = !m.binds_again("__getattr__")
            && m.lazy_listing
                .as_deref()
                .and_then(|listing| Some((listing, listing.plain.as_ref()?)))
                .is_some_and(|(listing, plain)| {
                    !plain.serves(name)
                        && matches!(
                            self.late_star_binding(m, "__getattr__"),
                            StarBinding::Unbound
                        )
                        && self.lazy_listing(m).is_some()
                        && hook_fixed(self, m, listing)
                });
        !proven_rejects
    }

    /// Shared graph budget for [`Self::package_star_may_shadow`] across a check or file pass.
    pub fn star_shadow_budget(&self) -> Budget {
        Budget::of_graph(
            "heki_effect::resolver::public::package_star_may_shadow",
            self.modules.len(),
        )
    }

    /// Whether any star import of `package` (directly or transitively through project modules'
    /// star imports) may export `name`, respecting `__all__` and private-name rules, including
    /// implicitly bound child submodules (`from .sub import X` installing `sm.sub`), and treating
    /// any external/unread star source or budget exhaustion conservatively as shadowing.
    pub fn package_star_may_shadow(&self, budget: &Budget, package: &str, name: &str) -> bool {
        let Some(stars) = self.module(package).and_then(|m| m.star_imports.as_deref()) else {
            return false;
        };
        self.star_sources_may_shadow(budget, stars, name)
    }

    fn star_sources_may_shadow(&self, budget: &Budget, seeds: &[String], name: &str) -> bool {
        let may_export = |sm: &ModuleDecls| match sm.exports.as_deref() {
            Some(exports) => exports.iter().any(|n| n == name),
            None => sm.binds("__all__") || !name.starts_with('_'),
        };
        let source_shadows = |src: &str| {
            self.module(src).is_none_or(|sm| {
                sm.unread
                    || (may_export(sm)
                        && (sm.binds(name)
                            || self.holds_module(&format!("{}.{name}", sm.module_name))))
            })
        };
        if seeds.iter().any(|src| source_shadows(src)) {
            return true;
        }
        let start: Vec<&str> = seeds
            .iter()
            .filter_map(|src| self.module(src).filter(|sm| may_export(sm)))
            .map(|sm| sm.module_name.as_str())
            .collect();
        let walked = reach(
            budget,
            start,
            |mod_name, out| {
                if let Some(stars) = self
                    .module(mod_name)
                    .and_then(|m| m.star_imports.as_deref())
                {
                    for src in stars {
                        if let Some(sm) = self.module(src)
                            && may_export(sm)
                        {
                            out.push(sm.module_name.as_str());
                        }
                    }
                }
            },
            |mod_name| {
                let shadows = self
                    .module(mod_name)
                    .and_then(|m| m.star_imports.as_deref())
                    .is_some_and(|stars| stars.iter().any(|src| source_shadows(src)));
                if shadows {
                    Visit::Stop(())
                } else {
                    Visit::Expand
                }
            },
        );
        !matches!(walked, Answer::Known(None))
    }

    /// Whether another module or a late star import may rebind the import `name` of `m`.
    /// External star imports (direct or transitive through project star re-exports) keep `name`
    /// open unless the stdlib module is known never to export `"importlib"` (`importlib`,
    /// `os.path`).
    pub(crate) fn import_rebound_by_project(
        &self,
        m: &ModuleDecls,
        name: &str,
        asker: Asker,
    ) -> bool {
        if self.alias_rebound(&m.module_name, name, asker) {
            return true;
        }
        let stars = m.star_imports.as_deref().unwrap_or_default();
        let from = m
            .late_stars
            .as_deref()
            .and_then(|late| late.get(name).copied())
            .unwrap_or(0) as usize;
        let late: Vec<String> = stars
            .get(from..)
            .unwrap_or_default()
            .iter()
            .filter(|src| !(name == "importlib" && matches!(src.as_str(), "importlib" | "os.path")))
            .cloned()
            .collect();
        !late.is_empty()
            && (!matches!(self.late_star_binding(m, name), StarBinding::Unbound)
                || self.star_sources_may_shadow(&self.star_shadow_budget(), &late, name))
    }
}

/// What `from module import name` finds in a project module at run time, whatever the module
/// exports ([`ProjectDecls::import_finds`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFinds {
    /// Nothing: the import raises `ImportError`.
    Nothing,
    /// No attribute of the module, but its submodule of that name ([`ModuleFound::File`],
    /// [`ModuleFound::Namespace`]), which the import loads. `module.name` finds it only once
    /// some code has loaded it.
    Submodule,
    /// An attribute: a statement of the module may bind the name, a star import of it binds it,
    /// or its `__getattr__` serves it.
    Attribute,
    /// heki cannot tell.
    Open,
}

/// What importing a module by a name below a package of the project finds
/// ([`ProjectDecls::module_found`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleFound {
    /// The project's module of that name, analyzed or not: left out of the analysis, or an
    /// extension module, built or still to build from its source.
    File,
    /// A directory of the project without `__init__.py` that holds a module or another file: a
    /// namespace package, with no name of its own.
    Namespace,
    /// No module of the project, and code changes the `__path__` the import searches, which may
    /// lead it to a directory heki does not see, or the build of the project makes extension
    /// modules, of which it may be one.
    Open,
    /// No module.
    Nothing,
}

/// [`ProjectDecls::import_finds`] for the public names `names` of the module `m`. The answers are
/// those [`exported`] joins for every name, and what a module holds besides what it exports: its
/// imports, and the submodules of a package. What other code binds on the module object is
/// [`ProjectDecls::bound_after_module_body`]'s answer.
pub(super) fn import_finds(
    project: &ProjectDecls,
    m: &ModuleDecls,
    names: &[&String],
) -> Vec<ImportFinds> {
    let mut bound = BTreeSet::new();
    let known = star_names(project, m, &mut bound) && namespace_known(project, m);
    bound.extend(own_globals(m).chain(hook_names(m)).cloned());
    let finds = |name: &String| {
        if m.binds_at_end(name) || bound.contains(name) {
            return ImportFinds::Attribute;
        }
        // A module that binds `__path__` is a package to the import system.
        if !known || (!m.is_package && m.binds("__path__")) {
            return ImportFinds::Open;
        }
        if !m.is_package {
            return ImportFinds::Nothing;
        }
        match module_found(project, &format!("{}.{name}", m.module_name)) {
            ModuleFound::File | ModuleFound::Namespace => ImportFinds::Submodule,
            ModuleFound::Open => ImportFinds::Open,
            ModuleFound::Nothing => ImportFinds::Nothing,
        }
    };
    names.iter().map(|name| finds(name)).collect()
}

/// [`ProjectDecls::module_found`].
pub(super) fn module_found(project: &ProjectDecls, name: &str) -> ModuleFound {
    // The key this notes changes too when a module appears below the name, or the last one
    // there goes ([`super::DeclPasses::namespaces_changed`]).
    if project.module(name).is_some() {
        return ModuleFound::File;
    }
    let below = |m: &String| {
        m.strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('.'))
    };
    if project.modules.keys().any(below) {
        return ModuleFound::Namespace;
    }
    let package = name.rsplit_once('.').map_or("", |(package, _)| package);
    match project.search_under(package) {
        Search::Project => *(project.data_directories.get(name)).unwrap_or(&ModuleFound::Nothing),
        Search::ProjectFirst | Search::Anywhere => ModuleFound::Open,
    }
}

/// What the `__all__` of a project module lists ([`listed`]).
struct AllNames {
    names: BTreeSet<String>,
    /// No code changes the list, nor one it is built from, otherwise than in the statements
    /// heki reads it from ([`ProjectDecls::listing_changed`]).
    fixed: bool,
}

/// What the `__all__` of `m` lists: the names its body writes ([`ModuleDecls::exports`]), or its
/// own and those of each module it adds ([`ModuleDecls::all_from`]), through the modules they add
/// in turn. `None` when `m` has no `__all__` heki reads, or one of the added modules is no project
/// module or has none: the module is then read as one whose `__all__` heki does not read.
fn listed(project: &ProjectDecls, m: &ModuleDecls) -> Option<AllNames> {
    let mut all = AllNames {
        names: BTreeSet::new(),
        fixed: true,
    };
    let mut known = true;
    let walked = reach(
        &Budget::unmetered(ALL_FROM_OWNER),
        [m.module_name.as_str()],
        |module, out| {
            let added = project.module(module).and_then(|m| m.all_from.as_deref());
            let added = added.into_iter().flat_map(|a| &a.modules);
            out.extend(added.map(String::as_str));
        },
        |module| {
            let (names, m) = match project.module(module) {
                Some(m) => match (m.exports.as_deref(), m.all_from.as_deref()) {
                    (Some(names), _) => (names, m),
                    (None, Some(added)) => {
                        all.fixed &= !m.unread;
                        (&*added.names, m)
                    }
                    (None, None) => {
                        known = false;
                        return Visit::Stop(());
                    }
                },
                None => {
                    known = false;
                    return Visit::Stop(());
                }
            };
            all.names.extend(names.iter().cloned());
            all.fixed &= !project.listing_changed(m);
            Visit::Expand
        },
    );
    (known && matches!(walked, Answer::Known(_))).then_some(all)
}

/// Add the public names the star imports of `m` bind to `names`: a star import binds the names
/// its module's `__all__` lists, or else every public global of it, its plain imports and what
/// its own star imports bind included. `false` when a star import names a module that is no
/// project module, or one whose names heki does not all know ([`names_known`]).
fn star_names(project: &ProjectDecls, m: &ModuleDecls, names: &mut BTreeSet<String>) -> bool {
    let Some(stars) = m.star_imports.as_deref() else {
        return true;
    };
    let mut known = true;
    let walked = reach(
        &Budget::unmetered(STAR_OWNER),
        stars.iter().map(String::as_str),
        |source, out| {
            let star = (project.module(source)).filter(|s| listed(project, s).is_none());
            out.extend(
                star.into_iter()
                    .flat_map(|s| s.star_imports.iter().flatten())
                    .map(String::as_str),
            );
        },
        |source| {
            let Some(s) = project.module(source) else {
                known = false;
                return Visit::<()>::Prune;
            };
            if let Some(all) = listed(project, s) {
                known &= all.fixed;
                names.extend(all.names.into_iter().filter(|n| public_name(n)));
            } else {
                known &= names_known(project, s);
                let own = own_globals(s).chain(s.imports.keys());
                names.extend(own.filter(|n| public_name(n)).cloned());
            }
            Visit::Expand
        },
    );
    known && matches!(walked, Answer::Known(_))
}

/// [`ProjectDecls::public_paths`]: each project function and class that code outside the
/// project reaches by a public dotted path, with those paths: what a public module exports
/// ([`public_module`], [`exported`]) and names, followed through imports and module aliases
/// (`clean = normalize`) to its definition, and what an exported class reaches
/// ([`class_paths`]).
pub(super) fn public_paths(project: &ProjectDecls) -> (PublicPaths, PublicModules) {
    let mut paths: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
    let mut bodies: FxHashMap<&str, ClassBodies<'_>> = FxHashMap::default();
    let mut members: Members<'_> = FxHashMap::default();
    let mut exports = FxHashMap::default();
    let mut modules: Vec<&ModuleDecls> = (project.modules.values())
        .map(|m| m.as_ref())
        .filter(|m| public_module(m))
        .collect();
    modules.sort_unstable_by(|a, b| a.module_name.cmp(&b.module_name));
    for m in modules {
        let public = exported(project, m);
        for name in &public.names {
            let path = format!("{}.{name}", m.module_name);
            let named = project.object_named(&path, Asker::Production);
            match project.symbol(&named) {
                Symbol::Function(key, _) => {
                    paths.entry(key.fqn()).or_default().insert(path);
                }
                Symbol::Class(_) => {
                    if let Some(start) = class_key(project, &named) {
                        class_paths(project, &mut bodies, &mut members, start, &path, &mut paths);
                    }
                }
                _ => {}
            }
        }
        exports.insert(m.module_name.clone(), public);
    }
    let paths = (paths.into_iter())
        .map(|(definition, paths)| (definition, paths.into_iter().collect()))
        .collect();
    (paths, exports)
}

/// By fqn, the project functions and classes code outside the project reaches by a public
/// dotted path, with those paths, sorted ([`public_paths`]).
pub(super) type PublicPaths = FxHashMap<String, Vec<String>>;

/// By name, what each public module exports ([`public_paths`]).
pub(super) type PublicModules = FxHashMap<String, PublicModule>;

/// The public members of a project class ([`ProjectDecls::public_members`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicMembers {
    /// The names, sorted: those the class and its project bases declare
    /// ([`ProjectDecls::declared_names`]): methods, the attributes their methods set on `self`,
    /// and those their modules store by name on the classes or their instances.
    pub names: Vec<String>,
    /// heki knows every member the class gives: each class along its MRO is a project class or
    /// one of [`MEMBERLESS_BASES`], none has a metaclass but `type` and `abc.ABCMeta`, another
    /// `class` statement, a decorator outside [`PLAIN_CLASS_DECORATORS`] or one heki cannot
    /// resolve, an attribute set on an instance or on the class object by a name heki does not
    /// know, a body that may bind names heki does not read ([`super::ClassDecl::dynamic_body`]),
    /// or a `__getattr__` or `__getattribute__`.
    pub decided: bool,
}

/// The classes outside the project that give their subclasses no public member but special
/// methods.
const MEMBERLESS_BASES: &[&str] = &[
    "object",
    "builtins.object",
    "abc.ABC",
    "typing.Generic",
    "typing.Protocol",
    "typing_extensions.Generic",
    "typing_extensions.Protocol",
];

/// The class decorators that add no member to a class but special methods.
const PLAIN_CLASS_DECORATORS: &[&str] = &[
    "dataclasses.dataclass",
    "functools.total_ordering",
    "enum.unique",
    "typing.final",
    "typing.runtime_checkable",
    "typing_extensions.final",
    "typing_extensions.runtime_checkable",
];

/// [`ProjectDecls::public_members`]: the public members ([`public_member`]) the project class
/// `class` and the classes along its MRO declare ([`ProjectDecls::declared_names`]).
pub(super) fn members(project: &ProjectDecls, class: &str) -> PublicMembers {
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut decided = true;
    for k in project.mro(class).iter() {
        let Some(d) = project.class(k) else {
            decided &= MEMBERLESS_BASES.contains(&k.as_str());
            continue;
        };
        // What the class declares, the attributes its module stores by name on the class object
        // or on its instances included, also through `setattr` or `object.__setattr__`.
        let declared = project.declared_names(k).into_iter();
        names.extend(declared.filter(|n| public_member(n)).map(str::to_owned));
        let hooks = ["__getattr__", "__getattribute__"];
        decided &= !d.custom_metaclass
            && !project.unnamed_on_class(k, Asker::Production)
            && !project.unnamed_may_reach(k)
            && !d.unpacks_keywords
            && d.other_bases.is_empty()
            && !d.stores_any_attr
            && !d.adds_unnamed_attrs
            && !d.dynamic_body
            && !d.unresolved_decorator
            && (d.decorators.iter()).all(|c| PLAIN_CLASS_DECORATORS.contains(&c.head.as_str()))
            && !hooks.iter().any(|h| d.members.contains(*h));
    }
    PublicMembers {
        names: names.into_iter().collect(),
        decided,
    }
}

/// The methods and the nested classes each class of a module defines, by the qualname of the
/// class. Every statement of a class counts: a class defined on two branches
/// (`if sys.platform == "win32":`) has the methods and nested classes of both.
#[derive(Default)]
struct ClassBodies<'p> {
    members: FxHashMap<&'p str, BTreeSet<&'p str>>,
}

impl<'p> ClassBodies<'p> {
    fn of(m: &'p ModuleDecls) -> Self {
        let mut bodies = Self::default();
        for q in m.functions.keys().chain(m.classes.keys()) {
            if let Some((class, name)) = q.rsplit_once('.')
                && let Some((class, _)) = m.classes.get_key_value(class)
            {
                bodies.members.entry(class).or_default().insert(name);
            }
        }
        bodies
    }
}

/// The public members of each class [`class_paths`] has passed, by its module and qualname
/// ([`class_members`]): every exported class along whose lineage it is reads them again.
type Members<'p> = FxHashMap<(&'p str, &'p str), Rc<[(&'p str, Option<Member<'p>>)]>>;

/// What a public member name of a class statement gives: a project function, or a project
/// class by its module and qualname.
#[derive(Clone)]
enum Member<'p> {
    Function(String),
    Class((&'p str, &'p str)),
}

/// The project class `fqn` names, as its module's name and its qualname, both held by the
/// declarations.
fn class_key<'p>(project: &'p ProjectDecls, fqn: &str) -> Option<(&'p str, &'p str)> {
    class_of(project, fqn).map(|(m, qualname)| (m.module_name.as_str(), qualname))
}

/// The project class `fqn` names, as the declarations of its module and its qualname.
fn class_of<'p>(project: &'p ProjectDecls, fqn: &str) -> Option<(&'p ModuleDecls, &'p str)> {
    let (m, qualname) = project.split_module(fqn)?;
    let (qualname, _) = m.classes.get_key_value(qualname)?;
    Some((m, qualname.as_str()))
}

/// The public member names ([`public_member`]) of the class `qualname` of `decls`, each once in
/// the order it has them, with what each gives: a method one of its `class` statements defines,
/// the method its MRO finds under the name (`add = _add` in the body), or the project function
/// or class the name is bound to (`Builder = Builder`). A name bound to a plain value gives
/// nothing but hides the name of a later class.
fn class_members<'p>(
    project: &'p ProjectDecls,
    decls: &'p ModuleDecls,
    body: &ClassBodies<'p>,
    qualname: &'p str,
) -> Rc<[(&'p str, Option<Member<'p>>)]> {
    let m = decls.module_name.as_str();
    let class = format!("{m}.{qualname}");
    let defined = body.members.get(qualname);
    let names = (project.class(&class).into_iter())
        .flat_map(|d| d.members.iter().map(String::as_str))
        .chain(defined.into_iter().flatten().copied());
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let mut out = Vec::new();
    for name in names.filter(|n| public_member(n)) {
        if !seen.insert(name) {
            continue;
        }
        let method = format!("{qualname}.{name}");
        let runs = (defined.is_some_and(|d| d.contains(name))
            && decls.functions.contains_key(&method))
        .then(|| format!("{m}.{method}"))
        .or_else(|| project.mro_method(&class, name).map(|k| k.fqn()));
        let member = match runs {
            Some(method) => Some(Member::Function(method)),
            None => {
                let named = project.object_named(&format!("{class}.{name}"), Asker::Production);
                match project.symbol(&named) {
                    Symbol::Function(f, _) => Some(Member::Function(f.fqn())),
                    Symbol::Class(_) => class_key(project, &named).map(Member::Class),
                    _ => None,
                }
            }
        };
        out.push((name, member));
    }
    out.into()
}

/// The paths [`public_paths`] gives the project class `start`, exported as `path`, and what it
/// reaches: each public member ([`class_members`]) of the classes along its MRO, and of their
/// bases in another `class` statement of it (on another branch), that is a method, or a name
/// bound to a project function or class: a method a private base defines (`Client.fetch` of
/// `_Base.fetch`), a nested class of a base (`Client.Builder` of `Base.Builder`), a class the
/// body binds (`Factory = Builder`). The first class that has the name gives it.
fn class_paths<'p>(
    project: &'p ProjectDecls,
    bodies: &mut FxHashMap<&'p str, ClassBodies<'p>>,
    members: &mut Members<'p>,
    start: (&'p str, &'p str),
    path: &str,
    paths: &mut FxHashMap<String, BTreeSet<String>>,
) {
    // The path each class is first reached by.
    let mut reached: FxHashMap<(&'p str, &'p str), String> = FxHashMap::default();
    reached.insert(start, path.to_owned());
    let _ = reach(
        &Budget::unmetered(CLASS_OWNER),
        [start],
        |(module, qualname), out| {
            let class = format!("{module}.{qualname}");
            let path = reached[&(module, qualname)].clone();
            paths.entry(class.clone()).or_default().insert(path.clone());
            let other_bases =
                (project.class(&class).into_iter()).flat_map(|d| d.other_bases.iter().flatten());
            let lineage: Vec<String> = (project.mro(&class).iter().cloned())
                .chain(other_bases.flat_map(|b| project.mro(b).to_vec()))
                .collect();
            let mut found: FxHashSet<&str> = FxHashSet::default();
            for (decls, q) in lineage.iter().filter_map(|base| class_of(project, base)) {
                let m = decls.module_name.as_str();
                let given = match members.get(&(m, q)) {
                    Some(given) => Rc::clone(given),
                    None => {
                        let body = bodies.entry(m).or_insert_with(|| ClassBodies::of(decls));
                        let given = class_members(project, decls, body, q);
                        members.insert((m, q), Rc::clone(&given));
                        given
                    }
                };
                // The first class along the lineage that has the name gives it.
                for (name, member) in given.iter().filter(|(name, _)| found.insert(name)) {
                    match member {
                        Some(Member::Function(method)) => {
                            let member = format!("{path}.{name}");
                            paths.entry(method.clone()).or_default().insert(member);
                        }
                        Some(Member::Class(inner)) => {
                            reached
                                .entry(*inner)
                                .or_insert_with(|| format!("{path}.{name}"));
                            out.push(*inner);
                        }
                        None => {}
                    }
                }
            }
        },
        |_| Visit::<()>::Expand,
    );
}
