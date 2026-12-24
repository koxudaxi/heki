//! The methods of a module that change the object they run on and nothing else
//! ([`own_changes`]): an `invalidation` contract naming one takes a call of it as announcing
//! the change of its receiver only (`self._total = None`, `Item.cache.pop(id(self))`), and a call
//! of any other method as announcing that of every object (`Item.cache.clear()`).

use super::accessors::Accessor;
use super::{Asker, ModuleDecls, ProjectDecls, is_summarized_function};
use crate::FuncKey;
use crate::guards::CHANGING_METHODS;
use crate::invalidation::INITIALIZERS;
use heki_ir::small::SmallMap;
use heki_ir::{InstKind, IrFunction, ModuleIr, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};

/// Where a method got a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// The method's own object.
    Own,
    /// What [`Self::Own`] holds: an attribute of it, or an item of one.
    Held,
    /// A module global, a class, or an enclosing function's variable, or what these hold.
    Shared,
    /// A literal, or a value computed from the method's own object (`id(self)`) or not.
    Made { of_own: bool },
}

/// Builtins that change nothing they are given and return a value of their own.
const READING: &[&str] = &[
    "bool",
    "dict",
    "frozenset",
    "hash",
    "id",
    "int",
    "isinstance",
    "len",
    "list",
    "repr",
    "set",
    "str",
    "tuple",
];

/// Keep the methods of the module every definition of which makes [`own_changes`] only, the ones
/// that build their object aside.
pub(super) fn record(ir: &ModuleIr, decls: &mut ModuleDecls) {
    let methods = (ir.functions.iter())
        .filter(|f| is_summarized_function(f) && f.owner_class_qualname.is_some())
        .filter(|f| !INITIALIZERS.contains(&f.name.as_str()));
    let mut found: BTreeMap<&str, Option<BTreeSet<&str>>> = BTreeMap::new();
    for f in methods {
        let all = found
            .entry(&f.qualname)
            .or_insert_with(|| Some(BTreeSet::new()));
        *all = all.take().zip(own_changes(f)).map(|(all, of)| &all | &of);
    }
    let boxed = |attrs: BTreeSet<&str>| attrs.into_iter().map(Box::from).collect();
    let only_self: SmallMap<_, _> = (found.into_iter())
        .filter_map(|(name, attrs)| Some((Box::from(name), boxed(attrs?))))
        .collect();
    if !only_self.is_empty() {
        (decls.sparse.get_or_insert_with(Box::default)).changes_only_self = only_self;
    }
}

/// The attributes the method `f` assigns or deletes on its own object, where it changes that
/// object, what the object holds, or an entry of shared state under a key made from it, and
/// nothing else: `None` where it changes nothing, and where it makes a call heki does not follow
/// here. One pass over the instructions: a value the pass has not met yet, or a join gives, is
/// any object.
fn own_changes(f: &IrFunction) -> Option<BTreeSet<&str>> {
    let own = f.params.first()?;
    let mut values: FxHashMap<VarId, From> = FxHashMap::from_iter([(own.var, From::Own)]);
    let mut reading: FxHashSet<VarId> = FxHashSet::default();
    let mut attrs = BTreeSet::new();
    let mut changes = false;
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        let of = |v: &VarId| values.get(v).copied();
        let of_own = |v: &VarId| {
            let from = of(v);
            from.is_some_and(|from| !matches!(from, From::Shared | From::Made { of_own: false }))
        };
        let items = |obj: &VarId, key: Option<&VarId>| match of(obj) {
            Some(From::Shared) => key.is_some_and(of_own),
            from => from.is_some(),
        };
        // Whether the instruction changes only the method's own object, `None` for no change.
        let change = match &inst.kind {
            InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr, .. } => {
                attrs.insert(attr.as_str());
                Some(of(obj) == Some(From::Own))
            }
            InstKind::SubscriptStore { obj, index, .. }
            | InstKind::SubscriptDelete { obj, index, .. } => Some(items(obj, Some(index))),
            InstKind::MethodCall {
                recv, method, args, ..
            } => {
                // The argument of `update` holds the keys, and may hold others.
                let key = args.first().filter(|_| method != "update");
                Some(CHANGING_METHODS.contains(&method.as_str()) && items(recv, key))
            }
            InstKind::Call { callee_var, .. } => {
                (!callee_var.is_some_and(|v| reading.contains(&v))).then_some(false)
            }
            InstKind::StoreGlobal { .. } | InstKind::StoreDeref { .. } | InstKind::Await { .. } => {
                Some(false)
            }
            _ => None,
        };
        if change == Some(false) {
            return None;
        }
        changes |= change.is_some();
        let from = match &inst.kind {
            InstKind::Copy { src, .. } => of(src),
            InstKind::AttrLoad { attr, .. } if attr == "__class__" => Some(From::Shared),
            InstKind::AttrLoad { obj, .. }
            | InstKind::SubscriptLoad { obj, .. }
            | InstKind::MakeIter { iterable: obj, .. }
            | InstKind::IterNext { iter: obj, .. } => match of(obj) {
                Some(From::Own) => Some(From::Held),
                Some(From::Made { .. }) => None,
                from => from,
            },
            InstKind::LoadGlobal { dst, name, .. } => {
                if READING.contains(&name.as_str()) {
                    reading.insert(*dst);
                }
                Some(From::Shared)
            }
            InstKind::LoadDeref { .. } => Some(From::Shared),
            InstKind::Const { .. }
            | InstKind::AllocBuiltin { .. }
            | InstKind::DictLiteral { .. }
            | InstKind::BinOp { .. }
            | InstKind::BuildString { .. }
            | InstKind::Format { .. }
            | InstKind::Call { .. } => Some(From::Made {
                of_own: inst.kind.operands().iter().any(of_own),
            }),
            _ => None,
        };
        if let (Some(dst), Some(from)) = (inst.kind.dst(), from) {
            values.insert(dst, from);
        }
    }
    changes.then_some(attrs)
}

impl ProjectDecls {
    /// Whether a call of the project function `key` on an instance of `class` changes that
    /// instance only: an instance method [`record`] keeps, whose assignments and deletions run
    /// no setter or deleter there, which may change more.
    pub(crate) fn changes_only_self(&self, key: &FuncKey, class: &str, asker: Asker) -> bool {
        let instance_method = (self.function_decl(key))
            .is_some_and(|d| !d.is_classmethod && !d.is_staticmethod && !d.is_abstract);
        let module = self.module(&key.module).filter(|_| instance_method);
        let methods = module.and_then(|m| Some(&m.sparse.as_deref()?.changes_only_self));
        let attrs = methods.and_then(|methods| methods.get(key.qualname.as_str()));
        let runs_code = |attr: &str| {
            let mut kinds = [Accessor::Setter, Accessor::Deleter].into_iter();
            kinds.any(|kind| self.accessor((class, attr), kind, asker).is_some())
        };
        attrs.is_some_and(|attrs| !attrs.iter().any(|attr| runs_code(attr)))
    }
}
