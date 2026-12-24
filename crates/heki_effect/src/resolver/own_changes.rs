//! The methods of a module that change the object they run on and nothing else
//! ([`changes_only_self`]): an `invalidation` contract naming one takes a call of it as announcing
//! the change of its receiver only (`self._total = None`, `Item.cache.pop(id(self))`), and a call
//! of any other method as announcing that of every object (`Item.cache.clear()`).

use super::{ModuleDecls, ProjectDecls, accessors, is_summarized_function};
use crate::FuncKey;
use crate::guards::CHANGING_METHODS;
use crate::invalidation::INITIALIZERS;
use heki_ir::{InstKind, IrFunction, ModuleIr, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

/// Where a method got a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    /// The method's own object.
    Own,
    /// What an attribute of [`Self::Own`] holds.
    OwnAttr,
    /// An item of [`Self::OwnAttr`]: a container kept in it, or another object.
    OwnItem,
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

/// Keep the methods of the module every definition of which [`changes_only_self`], the ones that
/// build their object aside.
pub(super) fn record(ir: &ModuleIr, decls: &mut ModuleDecls) {
    // An assignment of a property runs its setter, which may change more.
    let set = ir
        .functions
        .iter()
        .filter(|f| accessors::defined_as(f).is_some());
    let properties: FxHashSet<&str> = set.map(|f| f.name.as_str()).collect();
    let methods = (ir.functions.iter())
        .filter(|f| is_summarized_function(f) && f.owner_class_qualname.is_some())
        .filter(|f| !INITIALIZERS.contains(&f.name.as_str()));
    let mut found: BTreeMap<&str, bool> = BTreeMap::new();
    for f in methods {
        *found.entry(&f.qualname).or_insert(true) &= changes_only_self(f, &properties);
    }
    let only_self = found.into_iter().filter(|(_, only)| *only);
    let only_self: Box<[Box<str>]> = only_self.map(|(name, _)| Box::from(name)).collect();
    if !only_self.is_empty() {
        (decls.sparse.get_or_insert_with(Box::default)).changes_only_self = only_self;
    }
}

/// Whether the method `f` changes something, all of it reached through its own object or an entry
/// of shared state under a key made from it, and makes no call heki does not follow here. One
/// pass over the instructions: a value the pass has not met yet, or a join gives, is any object.
fn changes_only_self(f: &IrFunction, properties: &FxHashSet<&str>) -> bool {
    let Some(own) = f.params.first() else {
        return false;
    };
    let mut values: FxHashMap<VarId, From> = FxHashMap::from_iter([(own.var, From::Own)]);
    let mut names: FxHashMap<VarId, &str> = FxHashMap::default();
    let mut changes = false;
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        let of = |v: &VarId| values.get(v).copied();
        let of_own = |v: &VarId| {
            let from = of(v);
            from.is_some_and(|from| !matches!(from, From::Shared | From::Made { of_own: false }))
        };
        let attribute = |obj: &VarId| matches!(of(obj), Some(From::Own | From::OwnAttr));
        let items = |obj: &VarId, by: &[VarId]| match of(obj) {
            Some(From::Shared) => by.iter().any(of_own),
            from => from.is_some(),
        };
        // Whether the instruction changes only the method's own object, `None` for no change.
        let change = match &inst.kind {
            InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr, .. } => {
                Some(attribute(obj) && !properties.contains(attr.as_str()))
            }
            InstKind::SubscriptStore { obj, index, .. }
            | InstKind::SubscriptDelete { obj, index, .. } => Some(items(obj, &[*index])),
            InstKind::MethodCall {
                recv, method, args, ..
            } => Some(
                (CHANGING_METHODS.contains(&method.as_str()) || method == "cache_clear")
                    && items(recv, args),
            ),
            InstKind::Call {
                callee_var, args, ..
            } => match callee_var.and_then(|v| names.get(&v)) {
                Some(&("setattr" | "delattr")) => Some(args.first().is_some_and(attribute)),
                Some(name) if READING.contains(name) => None,
                _ => Some(false),
            },
            InstKind::StoreGlobal { .. } | InstKind::StoreDeref { .. } | InstKind::Await { .. } => {
                Some(false)
            }
            _ => None,
        };
        match change {
            Some(false) => return false,
            Some(true) => changes = true,
            None => {}
        }
        let from = match &inst.kind {
            InstKind::Copy { src, .. } => of(src),
            InstKind::AttrLoad { attr, .. } if attr == "__class__" => Some(From::Shared),
            InstKind::AttrLoad { obj, .. } => match of(obj) {
                Some(From::Own) => Some(From::OwnAttr),
                from => from,
            },
            InstKind::SubscriptLoad { obj, .. }
            | InstKind::MakeIter { iterable: obj, .. }
            | InstKind::IterNext { iter: obj, .. } => match of(obj) {
                Some(From::Own | From::OwnAttr) => Some(From::OwnItem),
                Some(From::Made { .. }) => None,
                from => from,
            },
            InstKind::LoadGlobal { dst, name, .. } => {
                names.insert(*dst, name);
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
    changes
}

impl ProjectDecls {
    /// Whether a call of the project function `key` on an instance changes that instance only: an
    /// instance method [`record`] keeps.
    pub(crate) fn changes_only_self(&self, key: &FuncKey) -> bool {
        let instance_method = (self.function_decl(key))
            .is_some_and(|d| !d.is_classmethod && !d.is_staticmethod && !d.is_abstract);
        let sparse = (self.module(&key.module)).and_then(|m| m.sparse.as_deref());
        instance_method
            && sparse.is_some_and(|s| {
                (s.changes_only_self)
                    .binary_search_by(|name| (**name).cmp(&key.qualname))
                    .is_ok()
            })
    }
}
