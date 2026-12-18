//! What the project's modules offer the code that imports them, as the typing specification
//! reads a library's interface ("Library interface", PEP 8 "Public and internal interfaces"):
//! the names a module's `__all__` lists ([`exported_names`]), or else the names it defines and
//! re-exports ([`exported`]), and the project functions and classes those names reach
//! ([`public_paths`]).

use super::{Asker, ModuleDecls, ProjectDecls, Symbol, aliases_of};
use crate::ModuleInput;
use heki_ir::walk::{Budget, FnShape, Visit, reach};
use heki_ir::{BinOpKind, BuiltinKind, Change, Inst, InstKind, IrFunction, LastBindings, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;

/// Most names [`exported_names`] reads from an `__all__`: each name a star import of the module
/// binds is looked up in the list. Literal `__all__` lists of real packages hold up to about 900.
const MAX_EXPORTS: usize = 4096;

/// The owner of the walk over the modules star imports reach ([`exported`]).
const STAR_OWNER: &str = "heki_effect::resolver::public::exported";

/// The owner of the walk over the classes an exported class reaches ([`class_paths`]).
const CLASS_OWNER: &str = "heki_effect::resolver::public::class_paths";

/// [`ModuleDecls::exports`]: the module's `__all__`, when the module body binds it on every path
/// that finishes it ([`LastBindings::always_runs`]: where it stays unbound, a star import binds
/// every public name) to a tuple of string literals ([`heki_ir::ModuleConstants::str_tuples`]),
/// or to a list of them nothing changes: the module body uses the list only to bind `__all__`
/// ([`binds_only`]), and no code of the module changes it
/// ([`heki_ir::ModuleConstants::tables`]); or when the body builds it in the forms the typing
/// specification lists ([`built_names`]). Past [`MAX_EXPORTS`] names the star import is open.
pub(crate) fn exported_names(input: &ModuleInput<'_>) -> Option<Box<[String]>> {
    literal_names(input).or_else(|| built_names(input).map(Vec::into_boxed_slice))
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

/// The string literals of the display `v` that only the statement `by` reads ([`literal_display`]):
/// a list bound to a name may change before `by` reads it (`names.append(n)`).
fn own_display(body: &IrFunction, shape: &FnShape<'_>, v: VarId, by: &Inst) -> Option<Vec<String>> {
    let v = shape.copy_root(v);
    let held = aliases_of(body, [v]);
    let others = (body.blocks.iter().flat_map(|b| &b.insts)).any(|inst| {
        !std::ptr::eq(inst, by)
            && !matches!(inst.kind, InstKind::Copy { .. })
            && inst.kind.operands().iter().any(|o| held.contains(o))
    });
    if others {
        return None;
    }
    literal_display(shape, v)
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
/// changed by `+=` of such a display, `.extend` of one, and `.append` or `.remove` of a string
/// literal, each display read by nothing else ([`own_display`]). Each such statement runs on every path that finishes the body
/// ([`LastBindings::always_runs`]), so they run in the order of the body; the body reads
/// `__all__`, or the list it binds, for nothing else, and no other code of the module binds,
/// deletes, or changes it. `None` for any other form, which may list any names.
fn built_names(input: &ModuleInput<'_>) -> Option<Vec<String>> {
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
    let mut names: Option<Vec<String>> = None;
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
                            let by = shape.inst(value)?;
                            listed.extend(own_display(body, &shape, *rhs, by)?);
                            Some(listed)
                        }
                        _ => Some(literal_display(&shape, value)?),
                    };
                    names.as_ref()?;
                }
                Building::Call(method, args) => {
                    let listed = names.as_mut()?;
                    let arg = |i: usize| args.get(i).map(|a| shape.copy_root(*a));
                    match (method, args.len()) {
                        ("append", 1) => listed.push(shape.str_const(arg(0)?)?.to_owned()),
                        ("extend", 1) => listed.extend(own_display(body, &shape, args[0], inst)?),
                        ("remove", 1) => {
                            let name = shape.str_const(arg(0)?)?;
                            let at = listed.iter().position(|n| n == name)?;
                            listed.remove(at);
                        }
                        _ => return None,
                    }
                }
            }
        }
    }
    names.filter(|n| n.len() <= MAX_EXPORTS)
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

/// The public names a module exports ([`exported`]).
#[derive(Debug, Default)]
pub(crate) struct Exports {
    pub names: BTreeSet<String>,
}

/// The public names the module `m` exports: those its `__all__` lists, when heki reads it
/// ([`ModuleDecls::exports`]); else the module's own classes, functions, and other globals, the
/// imports it re-exports ([`ModuleDecls::reexports`]), what its star imports bind, and the names
/// its `__getattr__` serves. A plain import is the module's own business: the typing
/// specification makes it private.
pub(crate) fn exported(project: &ProjectDecls, m: &ModuleDecls) -> Exports {
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Some(listed) = m.exports.as_deref() {
        names.extend(listed.iter().filter(|n| public_name(n)).cloned());
        return Exports { names };
    }
    let top = |q: &&String| !q.contains('.');
    let own = (m.classes.keys().filter(top))
        .chain(m.functions.keys().filter(top))
        .chain(m.aliases.keys())
        .chain(m.unknown_globals.iter().filter(|n| m.binds(n)))
        .chain(&m.reexports);
    names.extend(own.filter(|n| public_name(n)).cloned());
    let served = (m.getattr_exports.iter()).flat_map(|g| g.served.keys());
    let listed = (m.lazy_listing.iter()).flat_map(|l| l.served.iter());
    names.extend(served.chain(listed).filter(|n| public_name(n)).cloned());
    star_names(project, m, &mut names);
    Exports { names }
}

/// The public names the star imports of `m` bind: a star import binds the names its module's
/// `__all__` lists, or else every public global of it, its plain imports and what its own star
/// imports bind included.
fn star_names(project: &ProjectDecls, m: &ModuleDecls, names: &mut BTreeSet<String>) {
    let Some(stars) = m.star_imports.as_deref() else {
        return;
    };
    let _ = reach(
        &Budget::unmetered(STAR_OWNER),
        stars.iter().map(String::as_str),
        |source, out| {
            let star = project.module(source).filter(|s| s.exports.is_none());
            out.extend(
                star.into_iter()
                    .flat_map(|s| s.star_imports.iter().flatten())
                    .map(String::as_str),
            );
        },
        |source| {
            let Some(s) = project.module(source) else {
                return Visit::<()>::Prune;
            };
            match s.exports.as_deref() {
                Some(listed) => names.extend(listed.iter().filter(|n| public_name(n)).cloned()),
                None => {
                    let top = |q: &&String| !q.contains('.');
                    let own = (s.imports.keys())
                        .chain(s.aliases.keys())
                        .chain(s.classes.keys().filter(top))
                        .chain(s.functions.keys().filter(top))
                        .chain(s.unknown_globals.iter().filter(|n| s.binds(n)));
                    names.extend(own.filter(|n| public_name(n)).cloned());
                }
            }
            Visit::Expand
        },
    );
}

/// [`ProjectDecls::public_paths`]: each project function and class that code outside the
/// project reaches by a public dotted path, with those paths: what a public module exports
/// ([`public_module`], [`exported`]) and names, followed through imports and module aliases
/// (`clean = normalize`) to its definition, and what an exported class reaches
/// ([`class_paths`]).
pub(super) fn public_paths(project: &ProjectDecls) -> FxHashMap<String, Vec<String>> {
    let mut paths: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
    let mut bodies: FxHashMap<&str, ClassBodies<'_>> = FxHashMap::default();
    let mut modules: Vec<&ModuleDecls> = (project.modules.values())
        .map(|m| m.as_ref())
        .filter(|m| public_module(m))
        .collect();
    modules.sort_unstable_by(|a, b| a.module_name.cmp(&b.module_name));
    for m in modules {
        for name in exported(project, m).names {
            let path = format!("{}.{name}", m.module_name);
            let named = project.object_named(&path, Asker::Production);
            match project.symbol(&named) {
                Symbol::Function(key, _) => {
                    paths.entry(key.fqn()).or_default().insert(path);
                }
                Symbol::Class(_) => class_paths(project, &mut bodies, &named, &path, &mut paths),
                _ => {}
            }
        }
    }
    (paths.into_iter())
        .map(|(definition, paths)| (definition, paths.into_iter().collect()))
        .collect()
}

/// The methods and the nested classes each class of a module defines, by the qualname of the
/// class. Every statement of a class counts: a class defined on two branches
/// (`if sys.platform == "win32":`) has the methods of both.
#[derive(Default)]
struct ClassBodies<'p> {
    methods: FxHashMap<&'p str, FxHashSet<&'p str>>,
    /// The name and the qualname of each nested class.
    nested: FxHashMap<&'p str, Vec<(&'p str, &'p str)>>,
}

impl<'p> ClassBodies<'p> {
    fn of(m: &'p ModuleDecls) -> Self {
        let mut bodies = Self::default();
        for q in m.functions.keys() {
            if let Some((class, name)) = q.rsplit_once('.')
                && let Some((class, _)) = m.classes.get_key_value(class)
            {
                bodies.methods.entry(class).or_default().insert(name);
            }
        }
        for q in m.classes.keys() {
            if let Some((class, name)) = q.rsplit_once('.')
                && let Some((class, _)) = m.classes.get_key_value(class)
            {
                bodies.nested.entry(class).or_default().push((name, q));
            }
        }
        bodies
    }
}

/// The paths [`public_paths`] gives the project class `class`, exported as `path`, and what it
/// reaches: each public member ([`public_member`]) the MRO finds first, a method a private base
/// defines included (`Client.fetch` of `_Base.fetch`), and each class a public name of it
/// holds, its own nested classes and those of its bases (`Client.Builder` of `Base.Builder`).
fn class_paths<'p>(
    project: &'p ProjectDecls,
    bodies: &mut FxHashMap<&'p str, ClassBodies<'p>>,
    class: &str,
    path: &str,
    paths: &mut FxHashMap<String, BTreeSet<String>>,
) {
    // A class as its module's name and its qualname, both held by the declarations.
    let key = |fqn: &str| -> Option<(&'p str, &'p str)> {
        let (m, qualname) = project.split_module(fqn)?;
        let (qualname, _) = m.classes.get_key_value(qualname)?;
        Some((m.module_name.as_str(), qualname.as_str()))
    };
    let Some(start) = key(class) else {
        return;
    };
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
            let mut found: FxHashSet<&str> = FxHashSet::default();
            for base in project.mro(&class).iter() {
                let Some((m, q)) = key(base) else {
                    continue;
                };
                let Some(decls) = project.module(m) else {
                    continue;
                };
                let body = bodies.entry(m).or_insert_with(|| ClassBodies::of(decls));
                let methods = body.methods.get(q);
                let nested = body.nested.get(q).map_or(&[][..], Vec::as_slice);
                let members = (project.class(base).into_iter())
                    .flat_map(|d| d.members.iter().map(String::as_str))
                    .chain(methods.into_iter().flatten().copied());
                for name in members.filter(|n| public_member(n)) {
                    if !found.insert(name) {
                        continue;
                    }
                    let method = project
                        .mro_method(&class, name)
                        .map(|k| k.fqn())
                        .or_else(|| {
                            (methods.is_some_and(|ms| ms.contains(name)))
                                .then(|| format!("{m}.{q}.{name}"))
                        });
                    let member = format!("{path}.{name}");
                    if let Some(method) = method {
                        paths.entry(method).or_default().insert(member);
                    } else if let Some(&(_, inner)) = nested.iter().find(|(n, _)| *n == name) {
                        reached.entry((m, inner)).or_insert(member);
                        out.push((m, inner));
                    }
                }
            }
        },
        |_| Visit::<()>::Expand,
    );
}
