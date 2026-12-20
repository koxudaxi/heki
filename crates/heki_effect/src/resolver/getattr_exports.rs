//! What a module's `__getattr__` (PEP 562) serves under the names no statement of the module
//! binds ([`ModuleDecls::getattr_exports`]). Python calls the hook for such a name, with the name;
//! heki follows the hook for a literal name where its code decides what the name gives: a branch
//! testing the name against literals (`if name == "Base":`, `name in ("Base", "Model")`, `name
//! in _EXPORTS`), or a value read from a table of the module keyed by the name (`_EXPORTS[name]`,
//! `_EXPORTS.get(name)`, also tested `is None`; a table being a module-level dict display of
//! string keys nothing changes in place, [`ModuleDecls::tables`]). The name is served what every
//! `return` it may reach gives: the table's value, what calling it or a function of the module
//! gives by the function's declarations (a class it defines in its body, also behind
//! `functools.lru_cache`, or the class object its annotation names), or the value any other
//! `return` gives, whatever the name. A `return` of anything else, of nothing, or of different
//! objects leaves the name unknown.
//!
//! A return may also hand the table's value to a function of the module that calls it when it
//! is a function object (`return _load(name, _EXPORTS[name])`, where `_load` returns `entry()`
//! past `isinstance(entry, str)` and `isinstance(entry, tuple)` tests): that serves what calling
//! the value gives.
//!
//! The hook may also be what a project function returns (`__getattr__, __dir__ =
//! make_hooks(__name__, _EXPORTS)`, [`GetattrExports::made_by`]): the function's module records
//! what the hook serves for a key of the table it takes, read through a closure cell bound to
//! that parameter, and under the literal names its code decides ([`hook_factories`]), and the
//! project puts the call's arguments in ([`Instance`]).
//!
//! Like the return facts, it is pass 1: inferred against the module's own declarations
//! completed against themselves, so it stays a function of the module's text. What other
//! modules change is the declarations' to see ([`ProjectDecls::served_by_getattr`]).

use super::{
    Asker, DirListing, FunctionDecl, GetattrExports, HookArg, HookParam, KeyServes, LazyListing,
    MadeBy, MadeHook, ModuleDecls, PlainServes, ProjectDecls, Symbol, Ty, TypeCtx, complete_decls,
};
use crate::ModuleInput;
use crate::imports::may_run_code;
use crate::infer::ParamCells;
use heki_ast::Span;
use heki_ir::walk::{Answer, Budget, Facts, FnShape, Join, KeySet, Sparse, Visit, fixpoint, reach};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, FunctionKind, GlobalStores,
    InstKind, IrFunction, ModuleIr, Terminator, UnaryOpKind, VarId,
};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// Record the exports of the module's own hook and the hooks its functions can make.
pub(super) fn record(input: &ModuleInput<'_>, decls: &mut ModuleDecls, kb: &EffectiveEcosystemKb) {
    let constants = &input.ir.constants;
    // A hook caching what it serves (`globals()[name] = value`) binds only names missing from
    // the module: the names it serves stay known, what they hold does not.
    if constants.dynamic && !constants.getattr_rebinds {
        return;
    }
    let functions = PlainFunctions::new(input.ir);
    let own = own_hook(input, decls, kb, &functions);
    decls.lazy_listing = lazy_listing(input, decls, &functions, own.as_ref()).map(Box::new);
    if let Some(Ok((hook, _, decided))) = &own {
        let served: Vec<String> = decided.served.keys().cloned().collect();
        let listed = |v: VarId| hook_lists_namespace(input.ir, &functions, hook, &served, v);
        decls.namespace_all |= decls.exports.is_none() && decided.all.is_some_and(listed);
        decls.hook_all = decided.all.is_some() || decided.names.contains("__all__");
    }
    if constants.dynamic {
        return;
    }
    decls.getattr_exports = getattr_exports(decls, own).map(Box::new);
    decls.hook_factories = hook_factories(input, decls, kb, &functions).map(Box::new);
}

/// The module's own `__getattr__`, with what it decides ([`Decider::hook_serves`]): `None`
/// for a module binding the hook's name again (`__getattr__ = other`), whose hook may be
/// another, and past the budget. `Err` with the call making the hook when a project function
/// makes it ([`made_by`]).
fn own_hook<'m>(
    input: &ModuleInput<'m>,
    decls: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
    functions: &PlainFunctions<'_>,
) -> Option<Result<(&'m IrFunction, VarId, Decided), MadeBy>> {
    // A module whose hook caches what it serves may rebind any definition behind the IR as
    // its declarations say, but the hook binds only names missing from the module: there the
    // statements binding the hook's name decide.
    let rebound = if input.ir.constants.dynamic {
        !GlobalStores::of(&input.ir.functions).once("__getattr__")
    } else {
        decls.rebound_definitions.contains("__getattr__")
    };
    let hook_bound_again = rebound
        || decls.imports.contains_key("__getattr__")
        || decls.aliases.contains_key("__getattr__")
        || decls.alias_paths.contains_key("__getattr__");
    if hook_bound_again {
        return None;
    }
    let Some((hook, name)) = heki_ir::module_getattr_hook(input.ir) else {
        return made_by(input, decls).map(Err);
    };
    let shape = FnShape::new(hook);
    decides_names(&shape, name).then_some(())?;
    let completed = own_completed(input, decls, kb);
    let cx = TypeCtx::new(input, &completed, kb);
    let decider = Decider {
        functions,
        ir: input.ir,
        cx: &cx,
        project: &completed,
        module: &decls.module_name,
    };
    Some(Ok((
        hook,
        name,
        decider.hook_serves(&shape, name, None, &[])?,
    )))
}

/// [`ModuleDecls::getattr_exports`] of the module `input` declares as `decls`, after its return
/// facts: `None` for a module serving no name heki follows, and past the budget. A module binding
/// names behind the IR (`exec`, a change through `globals()`, also the hook caching what it
/// serves) may bind a name before the hook runs, and one binding the hook's name again
/// (`__getattr__ = other`) may hold another hook: they serve none.
fn getattr_exports(
    decls: &ModuleDecls,
    own: Option<Result<(&IrFunction, VarId, Decided), MadeBy>>,
) -> Option<GetattrExports> {
    let hook_global = format!("{}.__getattr__", decls.module_name);
    let (hook, decided) = match own? {
        Ok((hook, _, decided)) => (hook, decided),
        Err(made) => {
            return Some(GetattrExports {
                served: BTreeMap::new(),
                globals: [hook_global].into(),
                made_by: Some(Box::new(made)),
            });
        }
    };
    let shape = FnShape::new(hook);
    let unbound = |key: &str| !decls.binds(key);
    let mut globals = own_globals(&shape, decls);
    globals.push(hook_global);
    let mut served = BTreeMap::new();
    for (key, (ty, read)) in decided.served {
        if unbound(&key) {
            globals.extend(read);
            served.insert(key, ty);
        }
    }
    globals.sort();
    globals.dedup();
    (!served.is_empty()).then_some(())?;
    Some(GetattrExports {
        served,
        globals: globals.into(),
        made_by: None,
    })
}

/// The module's own declarations completed against themselves, which the hooks are read against.
fn own_completed(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
) -> ProjectDecls {
    let own = ProjectDecls::new([decls.clone()]);
    ProjectDecls::new([complete_decls(input, decls.clone(), &own, kb)])
}

/// The call of a project function that the module binds its `__getattr__` to, once, at module
/// level and outside any loop ([`GetattrExports::made_by`]): `make_hook(...)`,
/// `make_hooks(...)[0]`, or a target of unpacking what it returns (`__getattr__, __dir__ =
/// make_hooks(...)`), passing no `*` or `**` unpacking. As for a `def`, no code of the module
/// loads the hook.
fn made_by(input: &ModuleInput<'_>, decls: &ModuleDecls) -> Option<MadeBy> {
    let ir = input.ir;
    let loads_hook = |kind: &InstKind| {
        matches!(kind, InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. }
            if name == "__getattr__")
    };
    let loaded = (ir.functions.iter()).any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| loads_hook(&i.kind))
    });
    if loaded || !GlobalStores::of(&ir.functions).once("__getattr__") {
        return None;
    }
    let body = ir.function(ir.module_fn);
    let shape = FnShape::new(body);
    let value = (body.blocks.iter())
        .filter(|b| shape.loop_depth(b.id) == 0)
        .flat_map(|b| &b.insts)
        .find_map(|i| match &i.kind {
            InstKind::StoreGlobal { name, value } if name == "__getattr__" => Some(*value),
            _ => None,
        })?;
    // The module body holds its names in values: the global a value is, by the store of it.
    let mut stored: FxHashMap<VarId, &String> = FxHashMap::default();
    for i in body.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::StoreGlobal { name, value } = &i.kind {
            stored.entry(shape.copy_root(*value)).or_insert(name);
        }
    }
    let global = |v: VarId| {
        let root = shape.copy_root(v);
        match &shape.inst(root)?.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => Some(name),
            _ => stored.get(&root).copied(),
        }
    };
    let mut call = shape.copy_root(value);
    let mut item = None;
    if let InstKind::SubscriptLoad {
        obj,
        index,
        is_slice: false,
        ..
    } = &shape.inst(call)?.kind
    {
        item = Some(u8::try_from(shape.int_const(shape.copy_root(*index))?).ok()?);
        call = shape.copy_root(*obj);
    }
    let InstKind::Call {
        callee_var: Some(callee),
        args,
        kwargs,
        star_from: None,
        ..
    } = &shape.inst(call)?.kind
    else {
        return None;
    };
    let callee = global(*callee)?;
    let factory = match decls.imports.get(callee) {
        Some(target) => target.clone(),
        None => (decls.functions.contains_key(callee))
            .then(|| format!("{}.{callee}", decls.module_name))?,
    };
    let arg = |a: VarId| match shape.inst(shape.copy_root(a)).map(|i| &i.kind) {
        Some(InstKind::Const { literal, .. }) => HookArg::Literal(literal.clone()),
        _ => global(a).map_or(HookArg::Other, |name| HookArg::Global(name.clone())),
    };
    let kwargs = (kwargs.iter())
        .map(|(key, a)| Some((key.clone()?, arg(*a))))
        .collect::<Option<Vec<_>>>()?;
    Some(MadeBy {
        factory,
        item,
        args: args.iter().map(|a| arg(*a)).collect(),
        kwargs,
    })
}

/// The entries of a table: each key with the type of its value ([`super::Table`]).
type Entries<'t> = &'t [(Box<str>, Option<Ty>)];

/// The functions taking a name a factory returns ([`returned_hooks`]).
type ReturnedHooks<'m> = Vec<(Option<u8>, &'m IrFunction, VarId)>;

/// The key standing for every key of a factory's table in the walk over a hook it makes: no
/// name a module binds or a literal spells it.
const ANY_KEY: &str = "\0key";

/// What a hook decides ([`Decider::hook_serves`]).
#[derive(Default)]
struct Decided {
    /// By literal name, the named object or class object served, with the module globals
    /// deciding it beyond those the hook reads.
    served: BTreeMap<String, (Ty, Vec<String>)>,
    /// What a key of the factory's table gets.
    keyed: Option<KeyServes>,
    /// The literal names the hook's tests name, and those it decides.
    literals: BTreeSet<String>,
    /// The literal names that reach a `return` of a value, whatever it gives.
    names: BTreeSet<String>,
    /// Only the literal names the hook tests reach a `return`, and nothing in the module changes
    /// the tables it tests them against ([`heki_ir::ModuleConstants::tables`]): for any other
    /// name it raises.
    closed: bool,
    /// What the one `return` that only `"__all__"` among the names reaches gives.
    all: Option<VarId>,
    /// The names the hook returns a value for when it runs no code but its tests of the name
    /// ([`Hook::plain_serves`]).
    plain: Option<PlainServes>,
}

/// Reads hooks against the declarations of their module.
struct Decider<'d> {
    functions: &'d PlainFunctions<'d>,
    ir: &'d ModuleIr,
    cx: &'d TypeCtx<'d>,
    project: &'d ProjectDecls,
    module: &'d str,
}

impl Decider<'_> {
    /// What the hook `shape` serves under the names it decides, given in `name`, with the
    /// closure cell `table_cell` read as a table of any keys ([`ANY_KEY`]); `None` past the
    /// budget, which covers the hook, the module body, and `more`.
    fn hook_serves(
        &self,
        shape: &FnShape<'_>,
        name: VarId,
        table_cell: Option<&str>,
        more: &[&IrFunction],
    ) -> Option<Decided> {
        let hook = shape.f;
        let any_keys: [(Box<str>, Option<Ty>); 1] =
            [(Box::from(ANY_KEY), Some(Ty::Ref(ANY_KEY.to_owned())))];
        let module_body = &self.ir.functions[self.ir.module_fn.0 as usize];
        let called = loaded_functions(self.functions, hook);
        let budget = Budget::of_functions(
            "heki_effect::resolver::getattr_exports",
            [hook, module_body]
                .into_iter()
                .chain(called)
                .chain(more.iter().copied()),
        );
        let reads = Hook {
            shape,
            name,
            decider: self,
            table_cell: table_cell.map(|cell| (cell, &any_keys[..])),
            budget: &budget,
            dispatches: RefCell::default(),
        };
        let reaching = reads.names_reaching(&budget).map(Some).open_means(None)?;
        let returns: Vec<(Option<VarId>, &Reaching<'_>)> = (shape.rpo().iter().enumerate())
            .filter_map(|(i, b)| match hook.block(*b).terminator {
                Terminator::Return(value) => Some((value, reaching.get(i)?)),
                _ => None,
            })
            .collect();
        // The names the hook decides: those a branch lets reach a `return`, and the keys of the
        // tables a `return` any name reaches reads.
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for (value, reach) in &returns {
            match reach {
                Reaching::Only(only) => names.extend(only.iter().copied()),
                Reaching::AllBut(but) => names.extend(
                    (value.and_then(|v| reads.keyed_return(v)).into_iter())
                        .flat_map(|(keyed, _)| keyed.entries.iter().map(|(key, _)| &**key))
                        .filter(|key| !but.contains(key)),
                ),
            }
        }
        let mut served: BTreeMap<&str, Served> = names
            .into_iter()
            .map(|key| (key, Served::Nothing))
            .collect();
        let inferred = self.cx.infer_types(hook);
        for (value, reach) in &returns {
            let keys: Vec<&str> = match reach {
                Reaching::Only(only) => (only.iter().copied())
                    .filter(|key| served.contains_key(key))
                    .collect(),
                Reaching::AllBut(but) => (served.keys().copied())
                    .filter(|key| !but.contains(key))
                    .collect(),
            };
            for key in keys {
                budget.take(1).then_some(())?;
                let given = match value {
                    Some(v) => reads.value_for(*v, key, |v| inferred.ty(v).cloned()),
                    // `return` alone, or the end of the body: `None`.
                    None => Served::Open,
                };
                let slot = served.get_mut(key)?;
                *slot = std::mem::replace(slot, Served::Nothing).join(given);
            }
        }
        // Code adds names to a table through another name of it too (`_names = _LAZY`, or the
        // parameter of a helper it hands the table to).
        let unfixed = |v: VarId| {
            reads.loaded_table(v).is_some()
                && (reads.global_loaded(v)).is_some_and(|g| !self.ir.constants.tables.contains(g))
        };
        let closed = (returns.iter()).all(|(_, reach)| matches!(reach, Reaching::Only(_)))
            && !(hook.blocks.iter().flat_map(|b| &b.insts))
                .filter_map(|i| i.kind.dst())
                .any(unfixed);
        let mut all_returns = (returns.iter()).filter(|(_, reach)| {
            matches!(reach, Reaching::Only(only) if only.iter().any(|n| *n == "__all__"))
        });
        let all = match (all_returns.next(), all_returns.next()) {
            (Some((Some(v), Reaching::Only(only))), None) if only.iter().count() == 1 => Some(*v),
            _ => None,
        };
        let mut out = Decided {
            literals: reads.tested_literals(),
            closed,
            all,
            plain: table_cell
                .is_none()
                .then(|| reads.plain_serves(&reaching))
                .flatten(),
            ..Decided::default()
        };
        for (key, served) in served {
            if key == ANY_KEY {
                out.keyed = match served {
                    Served::Entry(serves) => Some(serves),
                    _ => None,
                };
                continue;
            }
            out.literals.insert(key.to_owned());
            out.names.insert(key.to_owned());
            if let Served::Gives(ty @ (Ty::Ref(_) | Ty::Class(_)), read) = served {
                out.served.insert(key.to_owned(), (ty, read));
            }
        }
        Some(out)
    }
}

/// The functions of the module the hook `f` loads by name, which a walk of the hook may read.
fn loaded_functions<'m>(functions: &PlainFunctions<'m>, f: &IrFunction) -> Vec<&'m IrFunction> {
    let mut out: Vec<&IrFunction> = (f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| match &i.kind {
            InstKind::LoadGlobal { name, .. } => functions.get(name),
            _ => None,
        })
        .collect();
    out.sort_by_key(|g| g.id);
    out.dedup_by_key(|g| g.id);
    out
}

/// Module-level functions by name. A decorated or asynchronous definition, or a second
/// definition of any kind under the same name, prevents the name from identifying a plain def.
struct PlainFunctions<'m>(FxHashMap<&'m str, Option<&'m IrFunction>>);

impl<'m> PlainFunctions<'m> {
    fn new(ir: &'m ModuleIr) -> Self {
        let mut names = FxHashMap::default();
        for f in ir
            .functions
            .iter()
            .filter(|f| f.enclosing == Some(ir.module_fn) && !f.is_class_body)
        {
            let plain = f.kind == FunctionKind::Sync && f.decorators.is_empty();
            names
                .entry(f.qualname.as_str())
                .and_modify(|entry| *entry = None)
                .or_insert(plain.then_some(f));
        }
        Self(names)
    }

    fn get(&self, name: &str) -> Option<&'m IrFunction> {
        self.0.get(name).copied().flatten()
    }
}

/// Whether the hook may decide a name heki follows: it compares its name parameter `name` with
/// something, or reads a value keyed by it.
fn decides_names(shape: &FnShape<'_>, name: VarId) -> bool {
    let is_name = |v: VarId| shape.copy_root(v) == name;
    shape
        .f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .any(|i| match &i.kind {
            InstKind::Compare { lhs, rhs, .. } => is_name(*lhs) || is_name(*rhs),
            InstKind::SubscriptLoad { index, .. } => is_name(*index),
            InstKind::MethodCall { method, args, .. } => {
                method == "get" && args.first().is_some_and(|a| is_name(*a))
            }
            _ => false,
        })
}

/// The names that may reach a block ([`Hook::names_reaching`]): only those listed, or every
/// name but those listed (every name at the entry).
#[derive(Debug, Clone, PartialEq)]
enum Reaching<'n> {
    Only(KeySet<&'n str>),
    AllBut(KeySet<&'n str>),
}

impl<'n> Reaching<'n> {
    fn all() -> Self {
        Reaching::AllBut(KeySet::new())
    }

    /// The names `self` lets through for none, and none for the ones it lets through.
    fn complement(&self) -> Self {
        match self {
            Reaching::Only(names) => Reaching::AllBut(names.clone()),
            Reaching::AllBut(names) => Reaching::Only(names.clone()),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Reaching::Only(names) if names.is_empty())
    }

    /// The names of both `self` and `test`, the names a test lets take an edge.
    fn within(&self, test: &Self) -> Self {
        let minus = |a: &KeySet<&'n str>, b: &KeySet<&'n str>| {
            a.iter().filter(|n| !b.contains(n)).copied().collect()
        };
        match (self, test) {
            (Reaching::Only(a), Reaching::Only(b)) => {
                Reaching::Only(a.iter().filter(|n| b.contains(n)).copied().collect())
            }
            (Reaching::Only(a), Reaching::AllBut(b)) => Reaching::Only(minus(a, b)),
            (Reaching::AllBut(a), Reaching::Only(b)) => Reaching::Only(minus(b, a)),
            (Reaching::AllBut(a), Reaching::AllBut(b)) => {
                let mut both = a.clone();
                both.join(b);
                Reaching::AllBut(both)
            }
        }
    }
}

impl Join for Reaching<'_> {
    fn join(&mut self, other: &Self) -> bool {
        let joined = match (&*self, other) {
            (Reaching::Only(a), Reaching::Only(b)) => {
                let mut both = a.clone();
                both.join(b);
                Reaching::Only(both)
            }
            (Reaching::Only(a), Reaching::AllBut(b)) | (Reaching::AllBut(b), Reaching::Only(a)) => {
                Reaching::AllBut(b.iter().filter(|n| !a.contains(n)).copied().collect())
            }
            (Reaching::AllBut(a), Reaching::AllBut(b)) => {
                Reaching::AllBut(a.iter().filter(|n| b.contains(n)).copied().collect())
            }
        };
        let grew = joined != *self;
        *self = joined;
        grew
    }

    fn weight(&self) -> usize {
        match self {
            Reaching::Only(only) => only.weight(),
            Reaching::AllBut(but) => 1 + but.len(),
        }
    }
}

/// What the hook serves under one name so far: nothing yet (every `return` it reached raises
/// first), one object with the module globals deciding it, what a key of a factory's table gets
/// ([`ANY_KEY`]), or anything.
#[derive(Debug, Clone, PartialEq)]
enum Served {
    Nothing,
    Gives(Ty, Vec<String>),
    Entry(KeyServes),
    Open,
}

impl Served {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Served::Nothing, s) | (s, Served::Nothing) => s,
            (Served::Gives(a, mut read), Served::Gives(b, more)) if a == b => {
                read.extend(more);
                Served::Gives(a, read)
            }
            (Served::Entry(a), Served::Entry(b)) if a == b => Served::Entry(a),
            _ => Served::Open,
        }
    }
}

/// How a value is read from a table by the name ([`Keyed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lookup {
    /// `table[name]`, which raises `KeyError` for a missing key.
    Subscript,
    /// `table.get(name)`, `None` for a missing key.
    Get,
    /// `table.get(name, default)`.
    GetOr,
}

/// A value read from a table by the hook's name: the table's entries, and how. A factory's
/// table holds one entry for any of its keys ([`ANY_KEY`]).
struct Keyed<'t> {
    entries: &'t [(Box<str>, Option<Ty>)],
    lookup: Lookup,
    any_keys: bool,
}

impl Keyed<'_> {
    /// The table's value under `key`: `Some(None)` for a value of no type heki knows, `None` for
    /// a missing key.
    fn entry(&self, key: &str) -> Option<Option<&Ty>> {
        (self.entries.iter())
            .find(|(k, _)| &**k == key)
            .map(|(_, t)| t.as_ref())
    }
}

/// The hook being read: its shape, its name parameter, the declarations of its module, and the
/// closure cell holding the table of a factory making it, with that table's one entry.
struct Hook<'h> {
    shape: &'h FnShape<'h>,
    name: VarId,
    decider: &'h Decider<'h>,
    table_cell: Option<(&'h str, Entries<'h>)>,
    budget: &'h Budget,
    /// [`Hook::calls_its_param`] by function and parameter.
    dispatches: RefCell<FxHashMap<(&'h str, usize), bool>>,
}

impl<'h> Hook<'h> {
    fn is_name(&self, v: VarId) -> bool {
        self.shape.copy_root(v) == self.name
    }

    /// The module global `v` loads (through copies).
    fn global_loaded(&self, v: VarId) -> Option<&'h str> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::LoadGlobal { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The entries of the table `v` loads: a table of the module, or the one of a factory
    /// (`true`).
    fn loaded_table(&self, v: VarId) -> Option<(Entries<'h>, bool)> {
        if let Some((cell, entries)) = self.table_cell
            && matches!(self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::LoadDeref { name, .. }) if name == cell)
        {
            return Some((entries, true));
        }
        let d = self.decider;
        let global = self.global_loaded(v)?;
        // Built once for every reader of the declarations: asks as production code. A module
        // whose hook caches has its tables only for the hook ([`ModuleDecls::hook_cache_tables`]).
        let fqn = format!("{}.{global}", d.module);
        let cached = || {
            let (m, _) = d.project.split_module(&fqn)?;
            Some(&**m.hook_cache_tables.get(global)?)
        };
        let table = (d.project.table_or_keys(&fqn, Asker::Production)).or_else(cached)?;
        Some((table, false))
    }

    /// The value `v` is (through copies) when it is read from a table by the hook's name.
    fn keyed_value(&self, v: VarId) -> Option<Keyed<'h>> {
        let (table, lookup) = match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } if self.is_name(*index) => (*obj, Lookup::Subscript),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from: None,
                ..
            } if method == "get" && kwargs.is_empty() => match args.as_slice() {
                [key] if self.is_name(*key) => (*recv, Lookup::Get),
                [key, _] if self.is_name(*key) => (*recv, Lookup::GetOr),
                _ => return None,
            },
            _ => return None,
        };
        let (entries, any_keys) = self.loaded_table(table)?;
        Some(Keyed {
            entries,
            lookup,
            any_keys,
        })
    }

    /// The value read from a table by the name that the returned value `v` is, or whose call
    /// it gives (`true`): calling it, or a function of the module calling what it is handed
    /// ([`Self::dispatched`]).
    fn keyed_return(&self, v: VarId) -> Option<(Keyed<'h>, bool)> {
        let called =
            (self.callee(v).and_then(|c| self.keyed_value(c))).or_else(|| self.dispatched(v));
        match called {
            Some(keyed) => Some((keyed, true)),
            None => Some((self.keyed_value(v)?, false)),
        }
    }

    /// The value read from a table by the name that the call `v` of a function of the module
    /// passes by position, when calling the function with a function object there gives what
    /// calling the object gives ([`Self::calls_its_param`]).
    fn dispatched(&self, v: VarId) -> Option<Keyed<'h>> {
        let InstKind::Call {
            callee_var: Some(callee),
            args,
            kwargs,
            star_from: None,
            ..
        } = &self.shape.inst(self.shape.copy_root(v))?.kind
        else {
            return None;
        };
        let function = self.global_loaded(*callee).filter(|_| kwargs.is_empty())?;
        let (param, keyed) =
            (args.iter().enumerate()).find_map(|(i, a)| Some((i, self.keyed_value(*a)?)))?;
        self.calls_its_param(function, param).then_some(keyed)
    }

    /// Whether calling the module's function `function` with a function object at position
    /// `param` returns what calling that object gives: every `return` reached is a call of the
    /// parameter passing nothing, where a test `isinstance(param, C)` naming only classes of
    /// data values (`str`, `tuple`, ...), which a function object is no instance of, takes its
    /// false way. Any other test takes both.
    fn calls_its_param(&self, function: &'h str, param: usize) -> bool {
        let d = self.decider;
        *(self.dispatches.borrow_mut().entry((function, param))).or_insert_with(|| {
            let own = matches!(
                d.project.symbol(&format!("{}.{function}", d.module)),
                Symbol::Function(..)
            );
            own && d
                .functions
                .get(function)
                .is_some_and(|f| calls_param(d, f, param, self.budget).is_some())
        })
    }

    /// The value the call `v` is (through copies) calls.
    fn callee(&self, v: VarId) -> Option<VarId> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => Some(*c),
            _ => None,
        }
    }

    /// The names that may take each edge of the branch on `cond`, then and else, when its test
    /// decides them: `None` for a test of anything else.
    fn test(&self, cond: VarId) -> Option<(Reaching<'h>, Reaching<'h>)> {
        let mut negated = false;
        let mut v = self.shape.copy_root(cond);
        loop {
            match &self.shape.inst(v)?.kind {
                InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                } => {
                    negated = !negated;
                    v = self.shape.copy_root(*operand);
                }
                InstKind::Compare { op, lhs, rhs, .. } => {
                    let (holds, fails) = self.compared(*op, *lhs, *rhs)?;
                    return Some(if negated {
                        (fails, holds)
                    } else {
                        (holds, fails)
                    });
                }
                _ => return None,
            }
        }
    }

    /// The names that may make the comparison `lhs op rhs` true and those that may make it
    /// false: `==` and `in` hold for the literals tested and fail for every other name;
    /// `table.get(name) is not None` holds only for the keys of the table and fails for every
    /// name but the keys whose value heki knows to be no `None`.
    fn compared(
        &self,
        op: CompareOpKind,
        lhs: VarId,
        rhs: VarId,
    ) -> Option<(Reaching<'h>, Reaching<'h>)> {
        let (holds, fails) = match op {
            CompareOpKind::Eq | CompareOpKind::NotEq => {
                let literal = |name: VarId, other: VarId| {
                    let other = self.shape.copy_root(other);
                    self.is_name(name)
                        .then(|| self.shape.str_const(other))
                        .flatten()
                };
                let literal = literal(lhs, rhs).or_else(|| literal(rhs, lhs))?;
                let tested = KeySet::from_iter([literal]);
                (Reaching::Only(tested.clone()), Reaching::AllBut(tested))
            }
            CompareOpKind::In | CompareOpKind::NotIn => {
                let members = self.is_name(lhs).then(|| self.members(rhs)).flatten()?;
                (Reaching::Only(members.clone()), Reaching::AllBut(members))
            }
            CompareOpKind::Is | CompareOpKind::IsNot => {
                let is_none = |v: VarId| {
                    matches!(
                        self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
                        Some(InstKind::Const {
                            literal: ConstLiteral::None,
                            ..
                        })
                    )
                };
                let looked = if is_none(rhs) { lhs } else { rhs };
                let keyed = (self.keyed_value(looked))
                    .filter(|keyed| keyed.lookup == Lookup::Get && is_none(lhs) != is_none(rhs))?;
                let keys = keyed.entries.iter().map(|(key, _)| &**key).collect();
                let objects = (keyed.entries.iter())
                    .filter(|(_, t)| matches!(t, Some(Ty::Ref(_) | Ty::Class(_))))
                    .map(|(key, _)| &**key)
                    .collect();
                (Reaching::Only(keys), Reaching::AllBut(objects))
            }
            _ => return None,
        };
        let negated = matches!(
            op,
            CompareOpKind::NotEq | CompareOpKind::NotIn | CompareOpKind::Is
        );
        Some(if negated {
            (fails, holds)
        } else {
            (holds, fails)
        })
    }

    /// The string literals `name in v` tests the name against: a display of literals, or the
    /// keys of a table.
    fn members(&self, v: VarId) -> Option<KeySet<&'h str>> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                elems,
                ..
            } => (elems.iter())
                .map(|e| self.shape.str_const(self.shape.copy_root(*e)))
                .collect(),
            _ => Some(
                (self.loaded_table(v)?.0.iter())
                    .map(|(key, _)| &**key)
                    .collect(),
            ),
        }
    }

    /// The names that may reach each block, by its position in reverse postorder: any name at
    /// the entry, and along each edge the names that reach its block and that the branch's
    /// test lets take it. An exception edge is taken by every name reaching its block.
    fn names_reaching(&self, budget: &Budget) -> Answer<Facts<Reaching<'h>>> {
        let f = self.shape.f;
        let rpo = self.shape.rpo();
        let node = |b: heki_ir::BlockId| self.shape.rpo_index(b).map(|i| i as usize);
        let tests: Vec<Option<(Reaching<'h>, Reaching<'h>)>> = (rpo.iter())
            .map(|b| match f.block(*b).terminator {
                Terminator::Branch { cond, .. } => self.test(cond),
                _ => None,
            })
            .collect();
        let transfer = |i: usize, facts: &Facts<Reaching<'h>>| {
            if i == 0 {
                return Some(Reaching::all());
            }
            let b = rpo[i];
            let mut entry: Option<Reaching<'h>> = None;
            let mut add = |names: Reaching<'h>| match &mut entry {
                Some(e) => {
                    e.join(&names);
                }
                None => entry = Some(names),
            };
            let reached = (self.shape.preds(b).iter())
                .filter_map(|&p| Some((p, node(p).and_then(|n| Some((n, facts.get(n)?)))?)));
            for (p, (n, reach)) in reached {
                let pb = f.block(p);
                match (&pb.terminator, &tests[n]) {
                    (
                        Terminator::Branch {
                            then_bb, else_bb, ..
                        },
                        Some((then_names, else_names)),
                    ) => {
                        if *then_bb == b {
                            add(reach.within(then_names));
                        }
                        if *else_bb == b {
                            add(reach.within(else_names));
                        }
                    }
                    (terminator, _) if terminator.successors().contains(&b) => add(reach.clone()),
                    _ => {}
                }
                if pb.exc_target == Some(b) {
                    add(reach.clone());
                }
            }
            entry
        };
        let readers = |i: usize, out: &mut Vec<usize>| {
            let block = f.block(rpo[i]);
            out.extend(
                (block.terminator.successors().into_iter())
                    .chain(block.exc_target)
                    .filter_map(node),
            );
        };
        // A block is visited once, then once per name a predecessor's names gain, and once
        // when they become any name.
        let names: usize = (tests.iter().flatten())
            .map(|(a, b)| a.weight() + b.weight())
            .sum();
        let most_preds = (rpo.iter().map(|b| self.shape.preds(*b).len()).max()).unwrap_or(0);
        let spec = Sparse {
            nodes: rpo.len(),
            readers: &readers,
            max_visits: u32::try_from(2 + most_preds * (2 + names)).unwrap_or(u32::MAX),
        };
        fixpoint(budget, spec, transfer)
    }

    /// What the hook serves under `key` when it returns `v`, with the module globals deciding
    /// it beyond those the hook reads: a value read from a table by the name, what calling such
    /// a value or a function of the module gives, or what `v` is whatever the name (`typed`).
    fn value_for(&self, v: VarId, key: &str, typed: impl Fn(VarId) -> Option<Ty>) -> Served {
        match self.keyed_return(v) {
            Some((keyed, called)) => match (keyed.entry(key), called) {
                // `None()` raises, and so does a missing key of a subscript.
                (None, true) if keyed.lookup != Lookup::GetOr => Served::Nothing,
                (None, false) if keyed.lookup == Lookup::Subscript => Served::Nothing,
                (Some(_), true) if keyed.any_keys => Served::Entry(KeyServes::Called),
                (Some(_), false) if keyed.any_keys => Served::Entry(KeyServes::Value),
                (Some(Some(Ty::Ref(f))), true) => self.called(f),
                (Some(Some(t)), false) => Served::Gives(t.clone(), Vec::new()),
                _ => Served::Open,
            },
            None => match self.own_callee(v) {
                Some(f) => self.called(&f),
                None => typed(v).map_or(Served::Open, |t| Served::Gives(t, Vec::new())),
            },
        }
    }

    /// What calling `f` gives by the declarations of its module, when it is one of its
    /// functions ([`super::FunctionDecl::declared_return_as_named`]).
    fn called(&self, f: &str) -> Served {
        let given = match self.decider.project.symbol(f) {
            Symbol::Function(_, decl) => call_gives(decl),
            _ => None,
        };
        given.map_or(Served::Open, |(t, read)| Served::Gives(t, read))
    }

    /// The function of the module the call `v` calls by its name, by fqn.
    fn own_callee(&self, v: VarId) -> Option<String> {
        let d = self.decider;
        let fqn = format!("{}.{}", d.module, self.global_loaded(self.callee(v)?)?);
        matches!(d.project.symbol(&fqn), Symbol::Function(..)).then_some(fqn)
    }

    /// The names the hook returns a value for, when it runs no code but its tests of the name
    /// ([`LazyListing::plain`]): every branch of a block a served name reaches is an equality or
    /// membership test of the name that [`Self::compared`] reads, and every instruction there
    /// runs no code of its own ([`Self::is_inert`]). A name then takes the one path its tests
    /// give, and is served when a `return` reaches it and no `raise` does. Past an unread test,
    /// a call or an attribute read, the hook may raise `AttributeError` or load the submodule
    /// of a name that `names_reaching` lets reach a `return`.
    fn plain_serves(&self, reaching: &Facts<Reaching<'h>>) -> Option<PlainServes> {
        let (f, rpo) = (self.shape.f, self.shape.rpo());
        let (mut returns, mut raises): (Option<Reaching<'h>>, Option<Reaching<'h>>) = (None, None);
        let reached = rpo.iter().enumerate();
        for (b, reach) in reached.filter_map(|(i, b)| Some((b, reaching.get(i)?))) {
            let slot = match f.block(*b).terminator {
                Terminator::Return(_) => &mut returns,
                Terminator::Raise(_) | Terminator::Unreachable => &mut raises,
                Terminator::Jump(_) | Terminator::Branch { .. } => continue,
            };
            match slot.as_mut() {
                Some(joined) => {
                    joined.join(reach);
                }
                None => *slot = Some(reach.clone()),
            }
        }
        let served = returns?.within(&raises.map_or_else(Reaching::all, |r| r.complement()));
        let inert = rpo.iter().enumerate().all(|(i, b)| {
            let reached = reaching
                .get(i)
                .is_some_and(|r| !r.within(&served).is_empty());
            !reached || self.is_inert(f.block(*b))
        });
        let (except, names) = match &served {
            Reaching::Only(names) => (false, names),
            Reaching::AllBut(names) => (true, names),
        };
        (inert && self.tables_fixed()).then(|| PlainServes {
            except,
            names: names.iter().map(|n| (*n).to_owned()).collect(),
        })
    }

    /// Whether every table of the module the hook's tests read is fixed: nothing in the module
    /// changes it in place or hands it on, by any name ([`heki_ir::ModuleConstants::tables`]).
    /// The tables ([`Self::loaded_table`]) otherwise hold what the module's display says even
    /// where a helper empties them.
    fn tables_fixed(&self) -> bool {
        let fixed = |v: VarId| {
            (self.global_loaded(v))
                .is_none_or(|name| self.decider.ir.constants.tables.contains(name))
        };
        (self.shape.f.blocks.iter().flat_map(|b| &b.insts)).all(|i| match &i.kind {
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                rhs,
                ..
            } => fixed(*rhs),
            InstKind::SubscriptLoad { obj, .. } => fixed(*obj),
            InstKind::MethodCall { recv, .. } => fixed(*recv),
            _ => true,
        })
    }

    /// Whether the block runs no code of the program: its instructions are tests of the name
    /// that [`Self::compared`] reads exactly (`is` tests decide only some names), reads of a
    /// table by the name, or run none of their own ([`runs_no_code`]), and so is its branch.
    fn is_inert(&self, block: &heki_ir::BasicBlock) -> bool {
        let shape = self.shape;
        let exact = |op: &CompareOpKind, lhs: VarId, rhs: VarId| {
            matches!(
                op,
                CompareOpKind::Eq | CompareOpKind::NotEq | CompareOpKind::In | CompareOpKind::NotIn
            ) && self.compared(*op, lhs, rhs).is_some()
        };
        let inert = |kind: &InstKind| match kind {
            InstKind::Compare { op, lhs, rhs, .. } => exact(op, *lhs, *rhs),
            InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            } => {
                matches!(self.shape.inst(self.shape.copy_root(*operand)), Some(i) if matches!(&i.kind, InstKind::Compare { .. }))
            }
            InstKind::SubscriptLoad { dst, .. } | InstKind::MethodCall { dst, .. } => {
                self.keyed_value(*dst).is_some()
            }
            InstKind::Import { .. } => false,
            other => runs_no_code(self.decider.ir, shape, other),
        };
        let branches_on_the_name = match block.terminator {
            Terminator::Branch { cond, .. } => self.test(cond).is_some(),
            _ => true,
        };
        branches_on_the_name && block.insts.iter().all(|i| inert(&i.kind))
    }

    /// The literal names the hook's tests name.
    fn tested_literals(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for b in self.shape.rpo() {
            let Terminator::Branch { cond, .. } = self.shape.f.block(*b).terminator else {
                continue;
            };
            for reach in self.test(cond).into_iter().flat_map(|(a, b)| [a, b]) {
                let (Reaching::Only(names) | Reaching::AllBut(names)) = reach;
                out.extend(
                    (names.iter())
                        .filter(|n| **n != ANY_KEY)
                        .map(|n| (*n).to_owned()),
                );
            }
        }
        out
    }
}

/// What calling the function `decl` declares gives by the declarations of its module
/// ([`FunctionDecl::declared_return_as_named`]), with the globals it was inferred from.
fn call_gives(decl: &FunctionDecl) -> Option<(Ty, Vec<String>)> {
    (decl.declared_return_as_named()).map(|(t, read)| (decl.call_type(t), read.to_vec()))
}

/// The module's own globals the hook `shape` reads (no imports, which name another module's
/// object) ([`GetattrExports::globals`]).
fn own_globals(shape: &FnShape<'_>, decls: &ModuleDecls) -> Vec<String> {
    let mut out: Vec<String> = (shape.f.blocks.iter())
        .flat_map(|b| &b.insts)
        .filter_map(|i| match &i.kind {
            InstKind::LoadGlobal { name, .. } if !decls.imports.contains_key(name) => {
                Some(format!("{}.{name}", decls.module_name))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// [`Hook::calls_its_param`] of the function `f` and its parameter at `param`, walking the
/// blocks a function object there may reach, each once, within `budget`: `None` when it does
/// not hold.
fn calls_param(d: &Decider<'_>, f: &IrFunction, param: usize, budget: &Budget) -> Option<()> {
    let p = (f.params.get(param)).filter(|p| !p.is_vararg && !p.is_kwarg && !p.kw_only)?;
    let shape = FnShape::new(f);
    let is_param = |v: VarId| shape.copy_root(v) == p.var;
    let inferred = d.cx.infer_types(f);
    let classes = inferred.isinstance_args(f, d.project);
    // The way of the branch on `cond` a function object at the parameter takes, when the test
    // decides it: `Some(true)` for the true way.
    let taken = |cond: VarId| {
        let mut negated = false;
        let mut v = shape.copy_root(cond);
        loop {
            match &shape.inst(v)?.kind {
                InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand,
                    ..
                } => {
                    negated = !negated;
                    v = shape.copy_root(*operand);
                }
                InstKind::Call {
                    callee_var: Some(c),
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if kwargs.is_empty()
                    && matches!(inferred.ty(*c), Some(Ty::Ref(n)) if n == "builtins.isinstance") =>
                {
                    let (object, class) = (args.first()?, args.get(1)?);
                    let data = (classes.get(class))
                        .is_some_and(|cs| cs.iter().all(|c| DATA_CLASSES.contains(&c.as_str())));
                    return (is_param(*object) && data).then_some(negated);
                }
                _ => return None,
            }
        }
    };
    let returns_call = |v: Option<VarId>| {
        v.is_some_and(|v| {
            matches!(
                shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::Call { callee_var: Some(c), args, kwargs, star_from: None, .. })
                    if is_param(*c) && args.is_empty() && kwargs.is_empty()
            )
        })
    };
    let mut returns = 0usize;
    let next = |b: BlockId, out: &mut Vec<BlockId>| {
        let block = f.block(b);
        out.extend(block.exc_target);
        match block.terminator {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => match taken(cond) {
                Some(true) => out.push(then_bb),
                Some(false) => out.push(else_bb),
                None => out.extend([then_bb, else_bb]),
            },
            ref other => out.extend(other.successors()),
        }
    };
    // Stops at a `return` of anything else.
    let other_return = reach(budget, [BlockId(0)], next, |b| {
        match f.block(b).terminator {
            Terminator::Return(v) => {
                let calls = returns_call(v);
                returns += usize::from(calls);
                if calls {
                    Visit::Expand
                } else {
                    Visit::Stop(())
                }
            }
            _ => Visit::Expand,
        }
    });
    matches!(other_return, Answer::Known(None)).then_some(())?;
    (returns > 0).then_some(())
}

/// The builtin classes of data values, no instance of which is a function object.
const DATA_CLASSES: &[&str] = &[
    "builtins.str",
    "builtins.bytes",
    "builtins.bytearray",
    "builtins.tuple",
    "builtins.list",
    "builtins.dict",
    "builtins.frozendict",
    "builtins.set",
    "builtins.frozenset",
    "builtins.int",
    "builtins.float",
    "builtins.complex",
    "builtins.bool",
    "builtins.range",
    "builtins.memoryview",
];

/// [`ModuleDecls::hook_factories`] of the module `input` declares as `decls`: its plain
/// module-level functions every `return` of which gives the same functions that may take a
/// name (a function nested in it or one of the module, also as items of a tuple display), with
/// what each serves where heki follows it ([`made_hook`]).
fn hook_factories(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    kb: &EffectiveEcosystemKb,
    functions: &PlainFunctions<'_>,
) -> Option<BTreeMap<String, Box<[MadeHook]>>> {
    let ir = input.ir;
    let fixed = |f: &IrFunction| {
        functions.get(&f.qualname).is_some_and(|g| g.id == f.id)
            && !decls.rebound_definitions.contains(&f.qualname)
            && !decls.imports.contains_key(&f.qualname)
    };
    let factories: Vec<(&IrFunction, ReturnedHooks<'_>)> = (ir.functions)
        .iter()
        .filter(|f| f.enclosing == Some(ir.module_fn) && fixed(f))
        .filter_map(|f| Some((f, returned_hooks(ir, f, functions)?)))
        .collect();
    if factories.is_empty() {
        return None;
    }
    let completed = own_completed(input, decls, kb);
    let cx = TypeCtx::new(input, &completed, kb);
    let decider = Decider {
        functions,
        ir,
        cx: &cx,
        project: &completed,
        module: &decls.module_name,
    };
    let cells = ParamCells::of(ir);
    let mut out = BTreeMap::new();
    for (factory, hooks) in factories {
        let made: Vec<MadeHook> = (hooks.into_iter())
            .filter_map(|(item, hook, name)| {
                made_hook(&decider, &cells, decls, factory, item, hook, name)
            })
            .collect();
        if !made.is_empty() {
            out.insert(factory.qualname.clone(), made.into());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The functions that may take a name the factory `f` returns, by the item of the tuple it
/// returns (`None`: the value itself), with the parameter the name arrives in: what every
/// `return` of it gives alike.
fn returned_hooks<'m>(
    ir: &'m ModuleIr,
    f: &IrFunction,
    functions: &PlainFunctions<'m>,
) -> Option<ReturnedHooks<'m>> {
    let shape = FnShape::new(f);
    let hook = |v: VarId| match &shape.inst(shape.copy_root(v))?.kind {
        InstKind::MakeClosure {
            func_id: Some(id), ..
        } => {
            let g = ir.function(*id);
            let plain = g.kind == FunctionKind::Sync && !g.is_class_body;
            (plain && g.enclosing == Some(f.id)).then_some(g)
        }
        InstKind::LoadGlobal { name, .. } => functions.get(name),
        _ => None,
    };
    let mut returned: Option<Vec<(Option<u8>, &IrFunction)>> = None;
    for b in shape.rpo() {
        let Terminator::Return(v) = f.block(*b).terminator else {
            continue;
        };
        let v = shape.copy_root(v?);
        let hooks: Vec<(Option<u8>, &IrFunction)> = match &shape.inst(v)?.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems,
                ..
            } if shape.first_starred(v).is_none() => (elems.iter().enumerate())
                .filter_map(|(i, e)| Some((Some(u8::try_from(i).ok()?), hook(*e)?)))
                .collect(),
            _ => vec![(None, hook(v)?)],
        };
        let same = |a: &[(Option<u8>, &IrFunction)], b: &[(Option<u8>, &IrFunction)]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && x.1.id == y.1.id)
        };
        (returned.as_deref())
            .is_none_or(|r| same(r, &hooks))
            .then_some(())?;
        returned = Some(hooks);
    }
    let out: Vec<_> = (returned?.into_iter())
        .filter_map(|(item, g)| {
            let first = g.params.first()?;
            let takes_name = !first.is_vararg && !first.is_kwarg && !first.kw_only;
            let decides = takes_name && decides_names(&FnShape::new(g), first.var);
            decides.then_some((item, g, first.var))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// What the hook `hook` the factory `factory` returns serves ([`MadeHook`]), its name arriving
/// in `name`: the table it reads by the name is one closure cell bound to a parameter of the
/// factory, which neither the factory nor any function nested in it changes ([`only_read`]);
/// the hook stores nothing but behind tests of the factory's parameters ([`store_guards`]).
fn made_hook(
    decider: &Decider<'_>,
    cells: &ParamCells,
    decls: &ModuleDecls,
    factory: &IrFunction,
    item: Option<u8>,
    hook: &IrFunction,
    name: VarId,
) -> Option<MadeHook> {
    let ir = decider.ir;
    let shape = FnShape::new(hook);
    let is_name = |v: VarId| shape.copy_root(v) == name;
    let param_of = |cell: &str| {
        (cells.param(ir, hook, cell))
            .filter(|(owner, _)| owner.id == factory.id)
            .map(|(_, p)| p)
    };
    let mut table: Option<(&str, u8)> = None;
    for inst in hook.blocks.iter().flat_map(|b| &b.insts) {
        let read = match &inst.kind {
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } if is_name(*index) => *obj,
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "get" && args.first().is_some_and(|a| is_name(*a)) => *recv,
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
                ..
            } if is_name(*lhs) => *rhs,
            _ => continue,
        };
        let Some(InstKind::LoadDeref { name: cell, .. }) =
            shape.inst(shape.copy_root(read)).map(|i| &i.kind)
        else {
            continue;
        };
        let param = param_of(cell)?;
        table.is_none_or(|(c, _)| c == cell).then_some(())?;
        table = Some((cell, param));
    }
    if let Some((_, param)) = table
        && !only_read(ir, cells, factory, param)
    {
        return None;
    }
    let (guards, storing) = store_guards(&shape, |cell| param_of(cell))?;
    let decided = decider.hook_serves(&shape, name, table.map(|(cell, _)| cell), &[factory])?;
    // Without what a key gets, which keys are among the literals is not known: nothing.
    let table = match table {
        Some((_, param)) => Some((hook_param(factory, param)?, decided.keyed?)),
        None => None,
    };
    (table.is_some() || !decided.served.is_empty()).then_some(())?;
    // The factory's own reads decide which hook it returns (`return _hook` loads a global).
    let mut globals = own_globals(&shape, decls);
    globals.extend(own_globals(&FnShape::new(factory), decls));
    globals.push(format!("{}.{}", decls.module_name, factory.qualname));
    let served = (decided.served.into_iter())
        .map(|(key, (ty, read))| {
            globals.extend(read);
            (key, ty)
        })
        .collect();
    globals.sort();
    globals.dedup();
    Some(MadeHook {
        item,
        table,
        served,
        literals: decided.literals.into_iter().collect(),
        guards: (guards.into_iter())
            .map(|p| hook_param(factory, p))
            .collect::<Option<_>>()?,
        storing: storing.into(),
        globals: globals.into(),
        warns: calls_warn(hook),
    })
}

/// The parameter of the factory `f` at `position`, as a call binds it.
fn hook_param(f: &IrFunction, position: u8) -> Option<HookParam> {
    let p = f.params.get(usize::from(position))?;
    (!p.is_vararg && !p.is_kwarg).then(|| HookParam {
        position,
        name: p.name.clone(),
        pos_only: p.pos_only,
        kw_only: p.kw_only,
        default: p.default.clone(),
    })
}

/// Whether the factory `factory` and every function nested in it only read the object its
/// parameter at `param` holds: test it, read an item, call `get`, `keys`, `values` or `items`
/// on it, unpack it into a display, or hand it to `len`, `sorted`, `list`, `tuple`, `set`,
/// `frozenset` or `iter`.
fn only_read(ir: &ModuleIr, cells: &ParamCells, factory: &IrFunction, param: u8) -> bool {
    let own = &factory.params[usize::from(param)];
    let nested = |g: &IrFunction| ir.enclosing_functions(g).any(|e| e.id == factory.id);
    (ir.functions.iter())
        .filter(|g| g.id == factory.id || nested(g))
        .all(|g| {
            let shape = FnShape::new(g);
            let holds = |v: VarId| {
                let root = shape.copy_root(v);
                (g.id == factory.id && root == own.var)
                    || matches!(shape.inst(root).map(|i| &i.kind),
                        Some(InstKind::LoadDeref { name, .. })
                            if (g.id == factory.id && *name == own.name)
                                || cells.param(ir, g, name)
                                    .is_some_and(|(o, p)| o.id == factory.id && p == param))
            };
            g.blocks.iter().all(|b| {
                let phis = (b.phis.iter()).all(|phi| phi.incoming.iter().all(|(_, x)| !holds(*x)));
                let returned = matches!(b.terminator, Terminator::Return(Some(x)) if holds(x));
                phis && !returned
                    && b.insts
                        .iter()
                        .all(|i| reads_only(ir, &shape, &i.kind, &holds))
            })
        })
}

/// Whether the instruction `kind` only reads what the values `holds` names hold.
fn reads_only(
    ir: &ModuleIr,
    shape: &FnShape<'_>,
    kind: &InstKind,
    holds: &impl Fn(VarId) -> bool,
) -> bool {
    let reads = kind.operands().into_iter().any(holds);
    !reads
        || match kind {
            InstKind::SubscriptLoad { index, .. } => !holds(*index),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                holds(*recv)
                    && matches!(method.as_str(), "get" | "keys" | "values" | "items")
                    && !args
                        .iter()
                        .chain(kwargs.iter().map(|(_, a)| a))
                        .any(|a| holds(*a))
            }
            InstKind::AllocBuiltin { dst, elems, .. } => {
                (elems.iter().enumerate()).all(|(i, e)| !holds(*e) || shape.is_starred(*dst, i))
            }
            InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => {
                matches!(
                    callee.as_str(),
                    "len" | "sorted" | "list" | "tuple" | "set" | "frozenset" | "iter"
                ) && args.len() == 1
                    && kwargs.is_empty()
                    && is_builtin_load(ir, shape, *callee_var, callee)
            }
            other => matches!(
                other,
                InstKind::Copy { .. } | InstKind::Compare { .. } | InstKind::MakeClosure { .. }
            ),
        }
}

/// Whether the callee value `callee_var` of a call spelled `callee` is a global load of the real
/// builtin of that name: not a parameter or a local of the name, nor a name the module rebinds.
fn is_builtin_load(
    ir: &ModuleIr,
    shape: &FnShape<'_>,
    callee_var: Option<VarId>,
    callee: &str,
) -> bool {
    let constants = &ir.constants;
    !constants.dynamic
        && !constants.shadowed.contains(callee)
        && matches!(
            callee_var.and_then(|v| shape.inst(shape.copy_root(v))).map(|i| &i.kind),
            Some(InstKind::LoadGlobal { name, is_lazy_import: false, .. }) if name == callee
        )
}

/// The most factory parameters a hook's store guards may name: every combination of them is
/// decided at the factory ([`MadeHook::storing`]).
const MAX_GUARDS: usize = 6;

/// The factory's parameters guarding a store of the hook `shape` ([`MadeHook::guards`]) and
/// the combinations of them that reach a store ([`MadeHook::storing`]): a guard is a branch on
/// the closure cell of a parameter (`if cache:`), whose true way is cut when the parameter is
/// not among the open ones. `None` when the hook stores anything with every guard closed (a
/// store of a name, an attribute, or an item, `setattr` or `delattr`, or a method putting
/// entries into a mapping), or has more than [`MAX_GUARDS`] guards.
fn store_guards(
    shape: &FnShape<'_>,
    param_of: impl Fn(&str) -> Option<u8>,
) -> Option<(Vec<u8>, Vec<u32>)> {
    let f = shape.f;
    let guard = |b: BlockId| match f.block(b).terminator {
        Terminator::Branch { cond, then_bb, .. } => {
            match &shape.inst(shape.copy_root(cond))?.kind {
                InstKind::LoadDeref { name, .. } => Some((param_of(name)?, then_bb)),
                _ => None,
            }
        }
        _ => None,
    };
    let stores = |b: BlockId| {
        f.block(b).insts.iter().any(|i| match &i.kind {
            InstKind::Call { callee, .. } => matches!(callee.as_str(), "setattr" | "delattr"),
            InstKind::MethodCall { method, .. } => matches!(
                method.as_str(),
                "update" | "setdefault" | "__setitem__" | "__setattr__" | "pop" | "clear"
            ),
            kind => kind.dst().is_none() && !matches!(kind, InstKind::ExitWith { .. }),
        })
    };
    let mut params: Vec<u8> = (shape.rpo().iter())
        .filter_map(|b| Some(guard(*b)?.0))
        .collect();
    params.sort_unstable();
    params.dedup();
    (params.len() <= MAX_GUARDS).then_some(())?;
    // Whether the hook may store with the guards of the parameters in `open` taken.
    let may_store = |open: u32| {
        let budget = Budget::of_function("heki_effect::resolver::getattr_exports::store_guards", f);
        let next = |b: BlockId, out: &mut Vec<BlockId>| {
            let cut = guard(b)
                .filter(|(p, _)| {
                    let at = params.iter().position(|q| q == p);
                    at.is_none_or(|at| open & (1 << at) == 0)
                })
                .map(|(_, then)| then);
            out.extend(shape.succs(b).filter(|s| Some(*s) != cut));
        };
        let visit = |b: BlockId| {
            if stores(b) {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        };
        !matches!(
            reach(&budget, [BlockId(0)], next, visit),
            Answer::Known(None)
        )
    };
    if may_store(0) {
        return None;
    }
    let storing = (0..1u32 << params.len())
        .filter(|open| may_store(*open))
        .collect();
    Some((params, storing))
}

/// The hook a module's call of a factory makes ([`ProjectDecls::served_by_getattr`]): the
/// factory's [`MadeHook`] with the call's arguments.
pub(super) struct Instance<'p> {
    module: &'p ModuleDecls,
    hook: &'p MadeHook,
    /// The module's table the call passes, by fqn, with its entries, and what a key gets.
    table: Option<(String, Entries<'p>, KeyServes)>,
}

impl<'p> Instance<'p> {
    /// The hook the call `made` of the module `m` makes from the factory's `hook`, when the
    /// call binds the table parameter to a table of `m` and each store guard to a false
    /// literal (or leaves it at such a default). Another module storing into the table is
    /// [`ProjectDecls::getattr_open`]'s to see.
    pub(super) fn of(m: &'p ModuleDecls, made: &'p MadeBy, hook: &'p MadeHook) -> Option<Self> {
        let false_literal = |literal: &ConstLiteral| {
            matches!(
                literal,
                ConstLiteral::None | ConstLiteral::Bool(false) | ConstLiteral::Int(0)
            )
        };
        // The guards the call does not bind to a false literal are open: no combination of
        // them may reach a store.
        let open = (hook.guards.iter().enumerate())
            .filter(|(_, p)| match bound(made, p) {
                Bound::Arg(HookArg::Literal(literal)) | Bound::Default(Some(literal)) => {
                    !false_literal(literal)
                }
                _ => true,
            })
            .fold(0u32, |mask, (i, _)| mask | (1 << i));
        (hook
            .storing
            .iter()
            .all(|combination| combination & open != *combination))
        .then_some(())?;
        let table = match &hook.table {
            Some((param, serves)) => match bound(made, param) {
                Bound::Arg(HookArg::Global(name)) => {
                    let entries = m.table_or_keys(name)?;
                    Some((format!("{}.{name}", m.module_name), &entries[..], *serves))
                }
                _ => return None,
            },
            None => None,
        };
        Some(Self {
            module: m,
            hook,
            table,
        })
    }

    /// What the hook serves under `name`, with the module globals deciding it: under a key of
    /// the table, what its value is or calling it gives; under another literal name the hook
    /// decides, what its code gives. A key among the literals gets nothing.
    pub(super) fn serves(&self, name: &str) -> Option<(Ty, Vec<String>)> {
        let entry = (self.table.as_ref()).and_then(|(_, entries, serves)| {
            let (_, ty) = entries.iter().find(|(key, _)| &**key == name)?;
            Some((ty.as_ref(), *serves))
        });
        let given = match entry {
            Some(_) if self.hook.literals.iter().any(|l| l == name) => return None,
            Some((Some(Ty::Ref(f)), KeyServes::Called)) => call_gives(self.own_function(f)?)?,
            Some((Some(ty), KeyServes::Value)) => (ty.clone(), Vec::new()),
            Some(_) => return None,
            None => (self.hook.served.get(name)?.clone(), Vec::new()),
        };
        matches!(given.0, Ty::Ref(_) | Ty::Class(_)).then_some(given)
    }

    /// The names the hook serves, whatever they hold: the keys of the table that are not among
    /// its literals, and the literal names it follows. None for a hook that may warn, whose
    /// names a listing may leave out on purpose (deprecated names).
    pub(super) fn served_names(&self) -> Vec<String> {
        if self.hook.warns {
            return Vec::new();
        }
        let keys = (self.table.iter().flat_map(|(_, entries, _)| entries.iter()))
            .map(|(key, _)| key.to_string())
            .filter(|key| !self.hook.literals.contains(key));
        keys.chain(self.hook.served.keys().cloned()).collect()
    }

    /// The module's function of the fqn `f`.
    fn own_function(&self, f: &str) -> Option<&'p FunctionDecl> {
        let qualname = f
            .strip_prefix(self.module.module_name.as_str())?
            .strip_prefix('.')?;
        self.module.functions.get(qualname).map(|decl| &**decl)
    }

    /// The globals deciding what the hook serves ([`ProjectDecls::getattr_open`]): the
    /// factory's, the table, and each value of the table with the globals what calling it
    /// gives was inferred from.
    pub(super) fn globals(&self) -> Vec<String> {
        let mut out = self.hook.globals.to_vec();
        if let Some((fqn, entries, _)) = &self.table {
            out.push(fqn.clone());
            for (key, ty) in entries.iter() {
                if let Some(Ty::Ref(f)) = ty {
                    out.push(f.clone());
                }
                out.extend(self.serves(key).into_iter().flat_map(|(_, read)| read));
            }
        }
        out
    }
}

/// What a call binds a parameter of a factory to.
enum Bound<'a> {
    Arg(&'a HookArg),
    /// Nothing passed: the default, when it is a literal.
    Default(Option<&'a ConstLiteral>),
}

fn bound<'a>(made: &'a MadeBy, param: &'a HookParam) -> Bound<'a> {
    let at = usize::from(param.position);
    if !param.kw_only && at < made.args.len() {
        return Bound::Arg(&made.args[at]);
    }
    match (made.kwargs.iter()).find(|(key, _)| !param.pos_only && *key == param.name) {
        Some((_, arg)) => Bound::Arg(arg),
        None => Bound::Default(param.default.as_ref()),
    }
}

/// [`ModuleDecls::lazy_listing`] of a module with a `__getattr__` heki reads (`own`, [`own_hook`]):
/// the names its own hook serves and that the module does not bind, whether the hook binds each
/// before it returns it ([`binds_every_served`]) and may warn ([`calls_warn`]), the literal
/// `__all__`, and the list joins of the namespace with a table that `__dir__` or another plain
/// module function returns ([`returned_join`]).
fn lazy_listing(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
    functions: &PlainFunctions<'_>,
    own: Option<&Result<(&IrFunction, VarId, Decided), MadeBy>>,
) -> Option<LazyListing> {
    let ir = input.ir;
    let (served, binds_served, warns, globals, closed, plain) = match own? {
        Ok((hook, name, decided)) => {
            let unbound = |key: &&String| !decls.binds_at_end(key);
            let served: Box<[String]> = decided.names.iter().filter(unbound).cloned().collect();
            let warns =
                (std::iter::once(*hook).chain(loaded_functions(functions, hook))).any(calls_warn);
            let binds = binds_every_served(ir, &served, decls, hook, *name);
            let mut globals = own_globals(&FnShape::new(hook), decls);
            globals.push(format!("{}.__getattr__", decls.module_name));
            let plain = decided.plain.clone().filter(|_| defined_first(ir));
            (served, binds, warns, globals.into(), decided.closed, plain)
        }
        Err(_) => (Box::default(), false, false, Box::default(), false, None),
    };
    let body = ir.function(ir.module_fn);
    let all = (decls.exports.is_some())
        .then(|| {
            (body.blocks.iter().flat_map(|b| &b.insts)).find_map(|i| match &i.kind {
                InstKind::StoreGlobal { name, .. } if name == "__all__" => Some(i.span),
                _ => None,
            })
        })
        .flatten();
    let mut listings = Vec::new();
    for f in
        (ir.functions.iter()).filter(|f| functions.get(&f.qualname).is_some_and(|g| g.id == f.id))
    {
        let shape = FnShape::new(f);
        let walks = ListingWalks::new(ir, &served, &shape);
        // Each value is read once however many `return`s give it.
        let mut answers = FxHashMap::default();
        for b in shape.rpo() {
            let Terminator::Return(Some(v)) = f.block(*b).terminator else {
                continue;
            };
            let answer =
                (answers.entry(shape.copy_root(v))).or_insert_with(|| returned_join(&walks, v));
            let Some((span, table, dropped)) = answer.clone() else {
                continue;
            };
            listings.push(DirListing {
                function: f.qualname.clone(),
                span,
                table: table.to_owned(),
                dropped_prefixes: dropped.into(),
            });
        }
    }
    Some(LazyListing {
        served,
        binds_served,
        warns,
        all,
        globals,
        listings: listings.into(),
        closed,
        plain,
    })
}

/// Whether the instruction runs no code of the program: [`may_run_code`] says none, or it is a
/// `set` or `dict` display of string constants, which the interpreter hashes without calling any.
fn runs_no_code(ir: &ModuleIr, shape: &FnShape<'_>, kind: &InstKind) -> bool {
    let constant = |v: VarId| shape.str_const(shape.copy_root(v)).is_some();
    match kind {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::Set | BuiltinKind::Dict,
            elems,
            ..
        } => elems.iter().all(|e| constant(*e)),
        InstKind::DictLiteral { entries, .. } => entries
            .iter()
            .all(|e| matches!(e, heki_ir::DictEntry::KeyValue { key, .. } if constant(*key))),
        kind => !may_run_code(ir, kind),
    }
}

/// Whether the module body defines `__getattr__` on every path to its end (not under `if
/// TYPE_CHECKING:` or another condition, where the module may have no hook), and runs no code
/// before the definition that may import a module: a module another one imports while the
/// body runs finds the hook only if it is defined by then. The decorators of a definition run
/// before it binds its name, and no instruction of the body shows them
/// ([`heki_ir::ModuleIr::statement_uses`]). Sites that import before it are the import graph's to
/// read ([`ModuleImports::hook_comes_first`]).
fn defined_first(ir: &ModuleIr) -> bool {
    let body = ir.function(ir.module_fn);
    let shape = FnShape::new(body);
    let store = |i: &heki_ir::Inst| matches!(&i.kind, InstKind::StoreGlobal { name, .. } if name == "__getattr__");
    let defines = (body.blocks.iter()).find_map(|b| Some((b, b.insts.iter().find(|i| store(i))?)));
    let dominators = shape.dominators();
    defines.is_some_and(|(defining, def)| {
        (shape.rpo().iter())
            .filter(|b| matches!(body.block(**b).terminator, Terminator::Return(_)))
            .all(|end| dominators.dominates(defining.id, *end))
            && (body.blocks.iter().flat_map(|b| &b.insts))
                .all(|i| i.span.start >= def.span.end || runs_no_code(ir, &shape, &i.kind))
            && (ir.functions.iter())
                .filter(|f| f.enclosing == Some(ir.module_fn))
                .all(|f| (f.decorator_spans.iter()).all(|at| at.start >= def.span.end))
    })
}

/// Whether the hook `hook` binds the name it is called with (its parameter `name`) in the
/// module before every
/// `return` of a value: a store into `globals()` under the name, or `setattr` of the module
/// itself (`sys.modules[__name__]`), in a block every such `return` passes.
fn binds_every_served(
    ir: &ModuleIr,
    served: &[String],
    decls: &ModuleDecls,
    hook: &IrFunction,
    name: VarId,
) -> bool {
    let shape = FnShape::new(hook);
    let is_name = |v: VarId| shape.copy_root(v) == name;
    let kind = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    let is_globals = |v: VarId| {
        matches!(kind(v), Some(InstKind::Call { callee_var, callee, args, kwargs, .. })
            if callee == "globals" && args.is_empty() && kwargs.is_empty()
                && listing_builtin(ir, &shape, served, *callee_var, callee))
    };
    let global = |v: VarId, of: &str| matches!(kind(v), Some(InstKind::LoadGlobal { name, .. }) if name == of);
    // `sys.modules[__name__]`, `sys` being the module of that name.
    let sys = decls
        .imports
        .get("sys")
        .is_some_and(|target| target == "sys");
    let is_module = |v: VarId| match kind(v) {
        Some(InstKind::SubscriptLoad { obj, index, .. }) => {
            sys && global(*index, "__name__")
                && matches!(kind(*obj), Some(InstKind::AttrLoad { obj, attr, .. })
                    if attr == "modules" && global(*obj, "sys"))
        }
        _ => false,
    };
    let stores = |b: &heki_ir::BasicBlock| {
        b.insts.iter().any(|i| match &i.kind {
            InstKind::SubscriptStore { obj, index, .. } => is_globals(*obj) && is_name(*index),
            InstKind::Call {
                callee_var,
                callee,
                args,
                ..
            } => {
                callee == "setattr"
                    && listing_builtin(ir, &shape, served, *callee_var, callee)
                    && matches!(&args[..], [module, key, _] if is_module(*module) && is_name(*key))
            }
            _ => false,
        })
    };
    let storing: Vec<BlockId> = (hook.blocks.iter())
        .filter(|b| stores(b))
        .map(|b| b.id)
        .collect();
    let dominators = shape.dominators();
    let returns = (shape.rpo().iter())
        .filter(|b| matches!(hook.block(**b).terminator, Terminator::Return(Some(_))))
        .collect::<Vec<_>>();
    !returns.is_empty()
        && returns
            .iter()
            .all(|r| storing.iter().any(|s| dominators.dominates(*s, **r)))
}

/// Whether the function `f` calls a function or method named `warn` (`warnings.warn`).
fn calls_warn(f: &IrFunction) -> bool {
    (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| match &i.kind {
        InstKind::Call { callee, .. } => callee == "warn" || callee.ends_with(".warn"),
        InstKind::MethodCall { method, .. } => method == "warn",
        _ => false,
    })
}

/// The answer at the end of a chain of values each made from one other: `link_of` gives a
/// value's answer (`Ok`), or the value it is made from (`Err`: `x` for `list(x)`). The chain is
/// walked with the engine on `budget`, its owner's one budget of the function
/// ([`ListingWalks`]), each value once; a chain that ends with no answer (a cycle, or past the
/// budget) answers `None`.
fn chain_end<T>(
    budget: &Budget,
    v: VarId,
    mut link_of: impl FnMut(VarId) -> Result<T, VarId>,
) -> Option<T> {
    let made_from = std::cell::Cell::new(None);
    let next = |_: VarId, out: &mut Vec<VarId>| out.extend(made_from.take());
    let visit = |x: VarId| match link_of(x) {
        Ok(answer) => Visit::Stop(answer),
        Err(from) => {
            made_from.set(Some(from));
            Visit::Expand
        }
    };
    reach(budget, [v], next, visit).open_means(None)
}

/// The walks reading the listings one function returns ([`returned_join`]): one budget of the
/// function for each owner, which every `return` of it shares, and the element appended to each
/// list ([`appended_elements`]), found in one scan of the function when a list first asks.
struct ListingWalks<'a, 'f> {
    ir: &'a ModuleIr,
    served: &'a [String],
    shape: &'a FnShape<'f>,
    returned: Budget,
    namespace: Budget,
    table: Budget,
    appended: std::cell::OnceCell<FxHashMap<VarId, Option<VarId>>>,
}

impl<'a, 'f> ListingWalks<'a, 'f> {
    fn new(ir: &'a ModuleIr, served: &'a [String], shape: &'a FnShape<'f>) -> Self {
        let of = |owner| Budget::of_function(owner, shape.f);
        Self {
            ir,
            served,
            shape,
            returned: of("heki_effect::resolver::getattr_exports::returned_join"),
            namespace: of("heki_effect::resolver::getattr_exports::is_namespace"),
            table: of("heki_effect::resolver::getattr_exports::table_global"),
            appended: std::cell::OnceCell::new(),
        }
    }

    /// The one element `append` adds to the list `acc` ([`appended_elements`]).
    fn appended(&self, acc: VarId) -> Option<VarId> {
        let all = (self.appended).get_or_init(|| appended_elements(self));
        all.get(&acc).copied().flatten()
    }

    /// The one argument of the call `kind` of `sorted` or `list`, which gives a new list of each
    /// element it holds: `key=` and `reverse=` only order them.
    fn listed_again(&self, kind: &InstKind) -> Option<VarId> {
        match kind {
            InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                star_from: None,
                ..
            } if matches!(callee.as_str(), "sorted" | "list")
                && args.len() == 1
                && (kwargs.iter())
                    .all(|(k, _)| matches!(k.as_deref(), Some("key" | "reverse")))
                && listing_builtin(self.ir, self.shape, self.served, *callee_var, callee) =>
            {
                Some(args[0])
            }
            _ => None,
        }
    }
}

/// For each value an instruction of the function reads (through copies), the element one
/// `append` of it adds when that call is the only instruction reading it besides copies, the
/// calls listing it again ([`ListingWalks::listed_again`]), and its own `sort`, and `None` when
/// another instruction reads it or a second `append` adds another.
fn appended_elements(w: &ListingWalks<'_, '_>) -> FxHashMap<VarId, Option<VarId>> {
    let shape = w.shape;
    let mut out: FxHashMap<VarId, Option<VarId>> = FxHashMap::default();
    let mut roots = Vec::new();
    for i in shape.f.blocks.iter().flat_map(|b| &b.insts) {
        let appended = match &i.kind {
            InstKind::Copy { .. } => continue,
            kind if sorts(kind) || w.listed_again(kind).is_some() => continue,
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "append" && args.len() == 1 => {
                Some((shape.copy_root(*recv), shape.copy_root(args[0])))
            }
            _ => None,
        };
        roots.clear();
        roots.extend(i.kind.operands().into_iter().map(|o| shape.copy_root(o)));
        roots.sort_unstable();
        roots.dedup();
        for root in &roots {
            let element = appended.filter(|(recv, _)| recv == root).map(|(_, e)| e);
            out.entry(*root)
                .and_modify(|e| *e = None)
                .or_insert(element);
        }
    }
    out
}

/// Whether `v` is the module's namespace as the names it holds: `globals()`, its `keys()`, or
/// `list` of either.
fn is_namespace(w: &ListingWalks<'_, '_>, v: VarId) -> bool {
    let (ir, served, shape) = (w.ir, w.served, w.shape);
    let link_of = |x: VarId| match shape.inst(shape.copy_root(x)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee_var,
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        }) if kwargs.is_empty() && listing_builtin(ir, shape, served, *callee_var, callee) => {
            match (callee.as_str(), &args[..]) {
                ("globals", []) => Ok(true),
                ("list", [a]) => Err(*a),
                _ => Ok(false),
            }
        }
        Some(InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        }) if method == "keys" && args.is_empty() && kwargs.is_empty() => Err(*recv),
        _ => Ok(false),
    };
    chain_end(&w.namespace, v, link_of).unwrap_or(false)
}

/// The module global `v` holds as a list of its names: the global itself, or `list` of it.
fn table_global<'f>(w: &ListingWalks<'_, 'f>, v: VarId) -> Option<&'f str> {
    let (ir, served, shape) = (w.ir, w.served, w.shape);
    let link_of = |x: VarId| match shape.inst(shape.copy_root(x)).map(|i| &i.kind) {
        Some(InstKind::LoadGlobal { name, .. }) => Ok(Some(name.as_str())),
        Some(InstKind::Call {
            callee_var,
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        }) if callee == "list"
            && kwargs.is_empty()
            && listing_builtin(ir, shape, served, *callee_var, callee) =>
        {
            match &args[..] {
                [a] => Err(*a),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    };
    chain_end(&w.table, v, link_of).flatten()
}

/// The table global a list `v` joins with the module's namespace, and the span of the join: a list or tuple display
/// unpacking both (`[*globals(), *_LAZY]`, `(*globals(), *__all__)`, each keeping every
/// element), or their concatenation (`list(globals()) + __all__`).
fn joined<'f>(w: &ListingWalks<'_, 'f>, v: VarId) -> Option<(Span, &'f str)> {
    let shape = w.shape;
    let v = shape.copy_root(v);
    let inst = shape.inst(v)?;
    let table = match &inst.kind {
        InstKind::AllocBuiltin {
            kind: BuiltinKind::List | BuiltinKind::Tuple,
            elems,
            ..
        } => {
            let starred = |i: usize| shape.is_starred(v, i);
            let ns = (elems.iter().enumerate()).any(|(i, e)| starred(i) && is_namespace(w, *e));
            let table = (elems.iter().enumerate())
                .filter(|(i, _)| starred(*i))
                .find_map(|(_, e)| table_global(w, *e));
            table.filter(|_| ns)
        }
        InstKind::BinOp {
            op: BinOpKind::Add,
            lhs,
            rhs,
            ..
        } => match (is_namespace(w, *lhs), is_namespace(w, *rhs)) {
            (true, false) => table_global(w, *rhs),
            (false, true) => table_global(w, *lhs),
            _ => None,
        },
        _ => None,
    };
    table.map(|table| (inst.span, table))
}

/// The join of the namespace with a table ([`joined`]) that `v`, a value the function returns,
/// holds with every element kept as many times as it occurs: the join itself, `sorted` or
/// `list` of it, or a list comprehension appending each element of it that only
/// `not n.startswith("...")` tests drop, with the prefixes they drop.
fn returned_join<'f>(w: &ListingWalks<'_, 'f>, v: VarId) -> Option<(Span, &'f str, Vec<String>)> {
    let shape = w.shape;
    // The call that reads the value the chain stands at.
    let reader = std::cell::Cell::new(None);
    let link_of = |x: VarId| {
        let x = shape.copy_root(x);
        if let Some((span, table)) = joined(w, x) {
            return Ok(Some((span, table, Vec::new())));
        }
        match shape.inst(x).map(|i| &i.kind) {
            Some(InstKind::AllocBuiltin {
                kind: BuiltinKind::List,
                elems,
                ..
            }) if elems.is_empty() => Ok(comprehension_join(w, x, reader.get())),
            kind => match kind.and_then(|kind| w.listed_again(kind)) {
                Some(list) => {
                    reader.set(shape.defining(x).map(|(at, _)| at));
                    Err(list)
                }
                None => Ok(scope_join(w, x)),
            },
        }
    };
    chain_end(&w.returned, v, link_of).flatten()
}

/// [`returned_join`] for the list `acc` a comprehension builds: its one change appends the
/// element the loop takes from a join ([`ListingWalks::appended`]), each branch of the function
/// either takes that loop's next element or tests `not element.startswith(prefix)` for a string
/// literal, and the call reading the list, in the block `reader`, runs once the loop has ended.
fn comprehension_join<'f>(
    w: &ListingWalks<'_, 'f>,
    acc: VarId,
    reader: Option<BlockId>,
) -> Option<(Span, &'f str, Vec<String>)> {
    let shape = w.shape;
    let element = w.appended(acc)?;
    let iterable = shape.iterated_by(element)?;
    let (span, table) = joined(w, shape.copy_root(iterable))?;
    let filled = reader.is_none_or(|at| {
        let filling = (shape.defining(element)).and_then(|(b, _)| shape.innermost(b));
        filling
            .is_some_and(|lp| !shape.in_body(lp, at) && shape.dominators().dominates(lp.header, at))
    });
    if !filled {
        return None;
    }
    Some((span, table, dropped_prefixes(shape, element)?))
}

/// [`comprehension_join`] for a comprehension that is a scope of its own ([`own_scope`]), whose
/// values the function only lists again: a generator gives them once.
fn scope_join<'f>(w: &ListingWalks<'_, 'f>, root: VarId) -> Option<(Span, &'f str, Vec<String>)> {
    let shape = w.shape;
    let (inner, element, first) = own_scope(w, root)?;
    let mut lists = Vec::new();
    let insts = (shape.f.blocks.iter()).flat_map(|b| b.insts.iter().map(|i| (b.id, i)));
    for (at, i) in insts {
        let reads = |o: &VarId| shape.copy_root(*o) == root;
        if matches!(i.kind, InstKind::Copy { .. }) || !i.kind.operands().iter().any(reads) {
            continue;
        }
        if w.listed_again(&i.kind).is_some() {
            lists.push(at);
        } else if !sorts(&i.kind) {
            return None;
        }
    }
    let generator = matches!(shape.inst(root)?.kind, InstKind::MakeGenExpr { .. });
    // A loop may list it again, and the generator is empty by then.
    if generator && !matches!(lists[..], [at] if shape.innermost(at).is_none()) {
        return None;
    }
    let (span, table) = joined(w, first)?;
    Some((span, table, dropped_prefixes(&inner, element)?))
}

/// Whether `kind` sorts a list in place, which keeps each element.
fn sorts(kind: &InstKind) -> bool {
    matches!(kind, InstKind::MethodCall { method, args, .. } if method == "sort" && args.is_empty())
}

/// The prefixes of the elements the loop taking `element` drops, when each branch of the function
/// either takes that loop's next element or tests `not element.startswith(prefix)` for a string
/// literal.
fn dropped_prefixes(shape: &FnShape<'_>, element: VarId) -> Option<Vec<String>> {
    let kind = |v: VarId| shape.inst(shape.copy_root(v)).map(|i| &i.kind);
    let mut dropped = Vec::new();
    for b in &shape.f.blocks {
        let Terminator::Branch { cond, .. } = b.terminator else {
            continue;
        };
        if shape.copy_root(cond) == element {
            continue;
        }
        let Some(InstKind::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        }) = kind(cond)
        else {
            return None;
        };
        let Some(InstKind::MethodCall {
            recv, method, args, ..
        }) = kind(*operand)
        else {
            return None;
        };
        let prefix = match &args[..] {
            [a] if method == "startswith" && shape.copy_root(*recv) == element => {
                shape.str_const(shape.copy_root(*a))?
            }
            _ => return None,
        };
        dropped.push(prefix.to_owned());
    }
    Some(dropped)
}

/// The scope of the comprehension or generator expression that gives `root`, the element its
/// first loop takes and the scope lists or yields as it is, and the iterable of that loop in the
/// function of `w`.
fn own_scope<'a>(w: &ListingWalks<'a, '_>, root: VarId) -> Option<(FnShape<'a>, VarId, VarId)> {
    let shape = w.shape;
    let (id, first) = match &shape.inst(root)?.kind {
        InstKind::Call {
            callee_var,
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => {
            let id = heki_ir::comprehension_id(*callee_var, callee)?;
            (heki_ir::FunctionId(id), *args.first()?)
        }
        InstKind::MakeGenExpr {
            func_id: Some(id),
            outer_iter,
            ..
        } => (*id, *outer_iter),
        _ => return None,
    };
    let inner = FnShape::new(w.ir.function(id));
    let element = match &shape.inst(root)?.kind {
        InstKind::Call { .. } => one_append(&inner, returned_list(&inner)?, |_| false)?,
        _ => one_yield(&inner)?,
    };
    let iterable = inner.copy_root(inner.iterated_by(element)?);
    (inner.inst(iterable).is_none() && iterable == VarId(0))
        .then(|| (inner, element, shape.copy_root(first)))
}

/// The value the one `yield` of a generator expression gives.
fn one_yield(shape: &FnShape<'_>) -> Option<VarId> {
    let mut given = (shape.f.blocks.iter().flat_map(|b| &b.insts)).filter_map(|i| match i.kind {
        InstKind::Yield { value, .. } => value,
        _ => None,
    });
    let value = given.next()?;
    given.next().is_none().then(|| shape.copy_root(value))
}

/// Whether `v`, what the hook `hook` returns for `"__all__"`, lists the public names of the
/// module's namespace ([`lists_public_names`]), read from `globals()` or from what the module's
/// `__dir__` lists ([`dir_lists_namespace`]).
fn hook_lists_namespace(
    ir: &ModuleIr,
    functions: &PlainFunctions<'_>,
    hook: &IrFunction,
    served: &[String],
    v: VarId,
) -> bool {
    let shape = FnShape::new(hook);
    let walks = ListingWalks::new(ir, served, &shape);
    let dir = functions.get("__dir__");
    let of_dir = |source: VarId| match shape.inst(shape.copy_root(source)).map(|i| &i.kind) {
        Some(InstKind::Call {
            callee_var: Some(callee_var),
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        }) if callee == "__dir__" && args.is_empty() && kwargs.is_empty() => {
            let loads_dir = matches!(
                shape.inst(shape.copy_root(*callee_var)).map(|i| &i.kind),
                Some(InstKind::LoadGlobal { name, .. }) if name == "__dir__"
            );
            loads_dir && dir.is_some_and(|d| dir_lists_namespace(ir, d))
        }
        _ => false,
    };
    lists_public_names(
        &walks,
        v,
        |_| false,
        |source| is_namespace(&walks, source) || of_dir(source),
    )
}

/// Whether the module body `body` binds `__all__` to a list of the public names of its
/// namespace ([`lists_public_names`] over `globals()` or `dir()`) after every other global it
/// binds, and no function of the module binds a global: then the list holds every global the
/// module binds.
pub(super) fn body_lists_namespace(ir: &ModuleIr) -> bool {
    let body = ir.function(ir.module_fn);
    let shape = FnShape::new(body);
    let elsewhere = (ir.functions.iter())
        .filter(|f| f.id != ir.module_fn)
        .flat_map(|f| f.blocks.iter().flat_map(|b| &b.insts))
        .any(|i| {
            matches!(
                i.kind,
                InstKind::StoreGlobal { .. } | InstKind::Delete { .. }
            )
        });
    if elsewhere || ir.constants.dynamic {
        return false;
    }
    let mut stores = (shape.rpo().iter()).flat_map(|b| {
        (body.block(*b).insts.iter()).filter_map(|i| match &i.kind {
            InstKind::StoreGlobal { name, value } => Some((name.as_str(), *value)),
            _ => None,
        })
    });
    let Some(value) = stores
        .by_ref()
        .find(|(name, _)| *name == "__all__")
        .map(|(_, v)| v)
    else {
        return false;
    };
    if stores.next().is_some() {
        return false;
    }
    let walks = ListingWalks::new(ir, &[], &shape);
    let source = |x: VarId| {
        is_namespace(&walks, x)
            || matches!(
                shape.inst(shape.copy_root(x)).map(|i| &i.kind),
                Some(InstKind::Call { callee_var, callee, args, kwargs, star_from: None, .. })
                    if callee == "dir" && args.is_empty() && kwargs.is_empty()
                        && listing_builtin(ir, &shape, &[], *callee_var, callee)
            )
    };
    let binds =
        |kind: &InstKind| matches!(kind, InstKind::StoreGlobal { name, .. } if name == "__all__");
    lists_public_names(&walks, value, binds, source)
}

/// The element the one `append` of the list `acc` adds, when the function reads the list for
/// nothing else but in the instructions `kept` accepts (and copies).
fn one_append(shape: &FnShape<'_>, acc: VarId, kept: impl Fn(&InstKind) -> bool) -> Option<VarId> {
    let mut element = None;
    for inst in shape.f.blocks.iter().flat_map(|b| &b.insts) {
        let reads = |v: &VarId| shape.copy_root(*v) == acc;
        match &inst.kind {
            InstKind::Copy { .. } => {}
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "append" && reads(recv) => {
                let arg =
                    (args.first()).filter(|a| args.len() == 1 && !reads(a) && element.is_none());
                element = Some(shape.copy_root(*arg?));
            }
            kind if kind.operands().iter().any(reads) && !kept(kind) => return None,
            _ => {}
        }
    }
    element
}

/// Whether `v` is a list comprehension appending each element of a source `source` accepts,
/// whose only filter is `not n.startswith("_")` (or none), and that the function reads for
/// nothing else but the instructions `kept` accepts: it lists the public names of the source,
/// and private ones only without the filter. From Python 3.12 the function runs the
/// comprehension's loop itself (PEP 709); before, the comprehension is a function of its own
/// (`__comp_<id>`), called with the iterable of its loop.
fn lists_public_names(
    w: &ListingWalks<'_, '_>,
    v: VarId,
    kept: impl Fn(&InstKind) -> bool,
    source: impl Fn(VarId) -> bool,
) -> bool {
    let shape = w.shape;
    let root = shape.copy_root(v);
    match shape.inst(root).map(|i| &i.kind) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::List,
            elems,
            ..
        }) if elems.is_empty() => {
            let Some(element) = one_append(shape, root, kept) else {
                return false;
            };
            let iterable = shape.iterated_by(element);
            iterable.is_some_and(|i| source(shape.copy_root(i))) && keeps_public(shape, element)
        }
        Some(InstKind::Call { .. }) => comprehension_lists(w, root, kept, source),
        _ => false,
    }
}

/// [`lists_public_names`] for a comprehension that is a scope of its own ([`own_scope`]).
fn comprehension_lists(
    w: &ListingWalks<'_, '_>,
    root: VarId,
    kept: impl Fn(&InstKind) -> bool,
    source: impl Fn(VarId) -> bool,
) -> bool {
    let shape = w.shape;
    let reads_call = (shape.f.blocks.iter().flat_map(|b| &b.insts)).any(|i| {
        !matches!(i.kind, InstKind::Copy { .. })
            && !kept(&i.kind)
            && i.kind
                .operands()
                .iter()
                .any(|o| shape.copy_root(*o) == root)
    });
    !reads_call
        && own_scope(w, root)
            .is_some_and(|(inner, element, first)| source(first) && keeps_public(&inner, element))
}

/// The empty list every return of the comprehension function `shape` gives.
fn returned_list(shape: &FnShape<'_>) -> Option<VarId> {
    let mut returned = shape.f.blocks.iter().filter_map(|b| match b.terminator {
        Terminator::Return(v) => Some(v.map(|v| shape.copy_root(v))),
        _ => None,
    });
    let first = returned.next()??;
    returned.all(|v| v == Some(first)).then_some(())?;
    matches!(
        shape.inst(first).map(|i| &i.kind),
        Some(InstKind::AllocBuiltin { kind: BuiltinKind::List, elems, .. }) if elems.is_empty()
    )
    .then_some(first)
}

/// Whether the only filter of the loop that takes `element` is `not element.startswith("_")`, or
/// there is none.
fn keeps_public(shape: &FnShape<'_>, element: VarId) -> bool {
    let kind = |x: VarId| shape.inst(shape.copy_root(x)).map(|i| &i.kind);
    let private_test = |test: VarId| {
        matches!(kind(test), Some(InstKind::MethodCall { recv, method, args, .. })
            if method == "startswith"
                && shape.copy_root(*recv) == element
                && matches!(&args[..], [a] if shape.str_const(shape.copy_root(*a)) == Some("_")))
    };
    let loop_of = (shape.defining(element)).and_then(|(at, _)| shape.innermost(at));
    loop_of.is_some_and(|lp| {
        (shape.f.blocks.iter())
            .filter(|b| shape.in_body(lp, b.id))
            .all(|b| match b.terminator {
                Terminator::Branch { cond, .. } if shape.copy_root(cond) != element => {
                    matches!(kind(cond), Some(InstKind::UnaryOp { op: UnaryOpKind::Not, operand, .. })
                        if private_test(*operand))
                }
                _ => true,
            })
    })
}

/// Whether every value the module's `__dir__` (the plain function `dir`) returns lists the
/// module's namespace and only adds names to it: `sorted` or `list` of `globals()` or its keys,
/// less a set of names that start with `_`, joined with a module global
/// (`sorted(globals().keys() - {"__dir__", "_TABLE"} | _TABLE)`). Names a filter of `_` drops are
/// no public names, so the public names it lists are those of the namespace, and those of the
/// global joined.
fn dir_lists_namespace(ir: &ModuleIr, dir: &IrFunction) -> bool {
    let shape = FnShape::new(dir);
    let walks = ListingWalks::new(ir, &[], &shape);
    let budget = Budget::of_function(
        "heki_effect::resolver::getattr_exports::dir_lists_namespace",
        dir,
    );
    let kind = |x: VarId| shape.inst(shape.copy_root(x)).map(|i| &i.kind);
    let private_names = |x: VarId| {
        matches!(kind(x), Some(InstKind::AllocBuiltin { kind: BuiltinKind::Set, elems, .. })
        if (elems.iter()).all(|e| {
            (shape.str_const(shape.copy_root(*e))).is_some_and(|n| n.starts_with('_'))
        }))
    };
    let link_of = |x: VarId| {
        let x = shape.copy_root(x);
        if is_namespace(&walks, x) {
            return Ok(true);
        }
        match kind(x) {
            Some(InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                star_from: None,
                ..
            }) if matches!(callee.as_str(), "sorted" | "list")
                && kwargs.is_empty()
                && args.len() == 1
                && listing_builtin(ir, &shape, &[], *callee_var, callee) =>
            {
                Err(args[0])
            }
            Some(InstKind::BinOp {
                op: BinOpKind::Sub,
                lhs,
                rhs,
                ..
            }) if private_names(*rhs) => Err(*lhs),
            Some(InstKind::BinOp {
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                ..
            }) if matches!(kind(*rhs), Some(InstKind::LoadGlobal { .. })) => Err(*lhs),
            _ => Ok(false),
        }
    };
    let returns: Vec<Option<VarId>> = (dir.blocks.iter())
        .filter_map(|b| match b.terminator {
            Terminator::Return(v) => Some(v),
            _ => None,
        })
        .collect();
    !returns.is_empty()
        && returns
            .into_iter()
            .all(|v| v.is_some_and(|v| chain_end(&budget, v, &link_of).unwrap_or(false)))
}

/// [`is_builtin_load`] for the listing reads: in a module whose only binding behind the IR is
/// its hook caching what it serves, a builtin is the real one unless the hook serves its name.
fn listing_builtin(
    ir: &ModuleIr,
    shape: &FnShape<'_>,
    served: &[String],
    callee_var: Option<VarId>,
    callee: &str,
) -> bool {
    let constants = &ir.constants;
    (!constants.dynamic || constants.getattr_rebinds)
        && !served.iter().any(|s| s == callee)
        && !constants.shadowed.contains(callee)
        && matches!(
            callee_var.and_then(|v| shape.inst(shape.copy_root(v))).map(|i| &i.kind),
            Some(InstKind::LoadGlobal { name, is_lazy_import: false, .. }) if name == callee
        )
}
