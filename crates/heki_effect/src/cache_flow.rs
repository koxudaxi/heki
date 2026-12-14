//! `MUT101` facts: a method's own writes of `self`
//! attributes, and the control flow from them to the points that invalidate or read a cached
//! property of its instance.
//!
//! They are read from the IR once, when the method is summarized, and kept in
//! [`crate::FileSummary::cache_flows`]: whether a write leaves a cached value behind is then
//! decided from these facts and the summaries alone, also for a method of a file that is not
//! checked (the language server checks one file).

use crate::guarded::{self, AfterStarts};
use crate::readonly::{ContainerKind, ReturnStep, Shared};
use crate::resolver::{ProjectDecls, namespace_load, plain_call, stores};
use crate::{
    CallSite, FuncKey, ReturnsHolding, TypeCtx, Val, aliases_of, container_mutator, guards,
    self_aliases,
};
use heki_ast::Span;
use heki_ir::walk::{self, Answer, Budget, Def, FnShape, Use, Visit};
use heki_ir::{
    BlockId, BuiltinKind, CompareOpKind, ConstLiteral, InstKind, IrFunction, Must, Progress,
    Terminator, VarId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// The `MUT101` facts of one definition of a method that writes a `self` attribute itself,
/// removes an entry of its own instance's `__dict__` (a read after the removal computes the
/// value again, which `MUT111` reads), stores one there, or makes a `self` call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheFlow {
    /// The attribute and property names the writes and events refer to, by index.
    pub names: Vec<String>,
    /// The method's own writes of `self.<attr>`, in source order.
    pub writes: Vec<SelfAttrWrite>,
    /// Every block of the method, by `BlockId`.
    pub blocks: Vec<FlowBlock>,
}

/// A write of `self.<attr>` in a method's own body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfAttrWrite {
    /// The attribute, an index into [`CacheFlow::names`].
    pub attr: u32,
    pub span: Span,
    pub block: BlockId,
    /// The write's instruction index in `block`.
    pub index: u32,
    /// `setdefault`, or a subscript store of a key an absence test of the same
    /// `self.<attr>` found missing: under `if k not in self.<attr>:`, or of an element of a
    /// fresh list or set filled only with such keys (`[k for k in keys if k not in
    /// self.<attr>]`).
    pub memo_shaped: bool,
    /// [`Self::memo_shaped`] only by a `None` or falsy test of `self.<attr>.get(k)`: the key may
    /// be there with such an item, which the store replaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing_by_get: bool,
    /// `self.<attr> = ...` / `del self.<attr>`: the attribute is rebound, not changed in place.
    pub rebinds: bool,
    /// The write runs only where a `None` / falsy test of `self.<attr>` found it unset
    /// (`if self.<attr> is None:`, `if not self.<attr>:`): a lazy initialization.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lazy_init: bool,
    /// The write runs only inside a lazy initialization of its object: where such a test of
    /// one of the object's attributes found it unset, on a branch every way out of which sets
    /// that attribute ([`guards::initializes`]): `if self._analyzed: return`, then
    /// `self.tags = ...` and `self._analyzed = True`. It runs once per object, as the stores
    /// of `__init__` do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_lazy_init: bool,
    /// What `MUT101`'s exact claim reads of the write ([`KeptWrite`]), boxed as `cache_flow`
    /// computes it only while an enabled rule reads it (`OptInFacts::kept_values`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Box<KeptWrite>>,
}

/// What `MUT101`'s exact claim reads of a write ([`SelfAttrWrite::kept`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptWrite {
    /// The literal key of an item store, delete, or `setdefault` call, as
    /// `EffectSummary::mutates_self_attrs` keys it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// An in-place change of a builtin container the attribute holds by its type (`MUT101`'s
    /// "Plain write").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<InPlaceChange>,
}

/// An in-place change of the builtin `list`, `dict`, or `set` an attribute holds by its type
/// (a construction or an annotation, R2): the method that makes it, called by name or run by
/// an item store or delete (`__setitem__`, `__delitem__`). Whether a project subclass of the
/// container replaces that method is decided where the claim is made
/// (`ProjectDecls::method_not_overridden`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InPlaceChange {
    pub kind: ContainerKind,
    pub method: String,
    pub by_name: bool,
}

/// The values kept in an instance `__dict__` (a `@cached_property`'s) a function may remove or
/// replace, on any object (`KeptFacts::removes_kept`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeptRemoval {
    #[default]
    Nothing,
    /// The values kept under these names: `del obj.<name>`, an item of an object's `__dict__`
    /// stored or removed under the key `<name>`.
    Named(Box<BTreeSet<String>>),
    /// Any: clearing or replacing an object's `__dict__`, waiting while other code runs
    /// (`await`), or running code heki does not follow (a call it cannot resolve, a library
    /// call outside the catalog, a catalog call handed a callable, an instance of a project
    /// class, or a value of unknown type, a call whose targets are not every implementation it
    /// can run).
    Any,
}

impl KeptRemoval {
    /// Whether the value kept under `name` may be removed or replaced.
    pub fn removes(&self, name: &str) -> bool {
        match self {
            Self::Nothing => false,
            Self::Named(names) => names.contains(name),
            Self::Any => true,
        }
    }

    pub fn add(&mut self, name: &str) {
        match self {
            Self::Nothing => *self = Self::Named(Box::new(BTreeSet::from([name.to_owned()]))),
            Self::Named(names) => {
                names.insert(name.to_owned());
            }
            Self::Any => {}
        }
    }

    pub fn set_any(&mut self) {
        *self = Self::Any;
    }

    pub fn join(&mut self, other: &Self) {
        match other {
            Self::Nothing => {}
            Self::Named(names) => names.iter().for_each(|n| self.add(n)),
            Self::Any => self.set_any(),
        }
    }
}

/// What one instruction may do to the values kept in some object's `__dict__`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeptRemovalKind {
    /// Remove the value kept under this name, so that the getter runs again.
    Named(String),
    /// Replace the value kept under this name with another (a store).
    Replaces(String),
    /// Remove or replace any.
    Any,
    /// Hand control to the generator's consumer (`yield`), which may run anything before the
    /// method resumes; a caller of the method is that consumer, so it is no fact of the
    /// method's summary.
    Suspends,
    /// Run the bodies of the project generators whose call is at this span (a step of iterating
    /// what they return): what they remove is in their summaries.
    Runs(Span),
}

/// An instruction of a method that may remove a kept value ([`KeptRemovalKind`]).
#[derive(Debug, Clone)]
pub(crate) struct KeptPoint {
    pub block: BlockId,
    pub index: u32,
    pub kind: KeptRemovalKind,
}

impl SelfAttrWrite {
    /// A write that fills a memo rather than changing what was computed from the object: a
    /// memo-shaped write (`setdefault`, a store under `if k not in <obj>.<attr>:`), or an
    /// in-place change of an attribute named as a memo or cache ([`is_memo_name`]). Rebinding
    /// such an attribute is no memo operation (`self.cache_size = n`).
    pub fn fills_memo(&self, attr: &str) -> bool {
        self.memo_shaped || !self.rebinds && is_memo_name(attr)
    }

    /// Whether the write leaves what the object computes as it was: it fills a memo
    /// ([`Self::fills_memo`]) or initializes the object lazily ([`Self::lazy_init`],
    /// [`Self::in_lazy_init`]).
    pub fn fills_lazily(&self, attr: &str) -> bool {
        self.fills_memo(attr) || self.lazy_init || self.in_lazy_init
    }

    /// Whether the write cannot change what a cached property's getter or a `__hash__`
    /// computed from `attr`: a memo fill ([`Self::fills_memo`]), where a memo-shaped store that
    /// replaces no item ([`Self::missing_by_get`]) counts only when the reader reads the
    /// attribute by item alone ([`crate::EffectSummary::item_read_self_attrs`]) and
    /// a successful lookup establishes that the key was present.
    pub fn keeps_read_value(
        &self,
        decls: &ProjectDecls,
        receiver: &str,
        attr: &str,
        by_item: bool,
    ) -> bool {
        self.memo_shaped
            && !self.missing_by_get
            && by_item
            && lookup_requires_key(decls, receiver, attr)
            || !self.rebinds && is_memo_name(attr)
    }
}

/// A mixin may read a mapping that only its subclass declares. A Counter or a
/// custom `__missing__` can supply a value for a key that remains absent.
fn lookup_requires_key(decls: &ProjectDecls, receiver: &str, attr: &str) -> bool {
    let ty = decls
        .member_type(receiver, attr, false)
        .and_then(|t| decls.declared_ty(&t));
    ty.as_ref()
        .and_then(crate::types::Ty::obj)
        .is_some_and(|obj| {
            !obj.open
                && matches!(
                    obj.class.as_str(),
                    "builtins.dict" | "collections.OrderedDict"
                )
                && ["__getitem__", "__missing__"]
                    .iter()
                    .all(|name| decls.method_not_overridden(&obj.class, name, false))
        })
}

/// Memo / cache dictionaries by name: a word of the attribute's name is `cache...` or `memo...`
/// (`self._cache`, `self.memo`, `self._resultCache`, `self.memoized`, `_CACHE`,
/// `HTTPCache`), not `memory`. A capital starts a word after a small letter, and after a
/// capital when a small letter follows it: a run of capitals is one word.
pub fn is_memo_name(attr: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    for part in attr.split('_') {
        let chars: Vec<char> = part.chars().collect();
        let mut word = String::new();
        for (i, c) in chars.iter().enumerate() {
            let after_small = i > 0 && chars[i - 1].is_ascii_lowercase();
            let ends_capitals = i > 0
                && chars[i - 1].is_ascii_uppercase()
                && chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if c.is_ascii_uppercase() && (after_small || ends_capitals) {
                words.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
        }
        words.push(word);
    }
    words
        .iter()
        .any(|w| w.starts_with("cache") || w.starts_with("memo") && !w.starts_with("memor"))
}

/// A container a function fills with results computed from its arguments and hands them out
/// from again, as `functools.cache` keeps them ([`hand_memo`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandMemo {
    /// The container as the function names it: `self._cache`, `cls._cache`, `Configs._cache`,
    /// `_CACHE`.
    pub container: String,
    /// What a returned value shares with a kept one, joined over the returns that hand one out.
    pub shared: Shared,
}

/// A [`HandMemo`], and whether the memo keeps every result of its function.
pub(crate) struct MemoFound {
    pub memo: HandMemo,
    /// Every return a run can reach hands out, through copies and phis, an object the memo
    /// holds under one key when the function returns (read there, or stored there on the way,
    /// with no change of the container after it), and the container is typed a builtin `dict`
    /// wherever the function reads or fills it.
    pub exact: bool,
}

/// The holder number of a module global that is itself a memo container ([`hand_memo`]).
const GLOBAL_CONTAINER: u32 = u32::MAX;
/// The holder number of a method's receiver (`self`, `cls`) ([`hand_memo`]).
const RECEIVER: u32 = 0;

/// How a returned value reads a container under a key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lookup {
    /// `c[k]`.
    Item,
    /// `c.get(k)`.
    Get,
    /// `c.get(k, default)`: the default is no kept object.
    GetOr,
    /// `c.setdefault(k, v)`: the kept value, after storing `v` when `k` was missing.
    SetDefault,
}

/// Where a value is read from a container under a key: the instruction's block and index, the
/// container, the key, and the lookup ([`container_read`]).
type ContainerRead = ((BlockId, u32), VarId, VarId, Lookup);

/// A value the function returns that reads a container that outlives the call under a key.
struct MemoRead<'f> {
    value: VarId,
    /// The block and index of the instruction reading it.
    at: (BlockId, u32),
    /// The variable holding the container at the read.
    container: VarId,
    held: Held<'f>,
    key: VarId,
}

/// A store of a computed value into a container under a key derived from the arguments.
struct MemoFill<'f> {
    /// The variable holding the container at the store.
    container: VarId,
    held: Held<'f>,
    key: VarId,
    value: VarId,
    at: (BlockId, u32),
}

/// The memo `f` keeps its results in, when it is a cache by hand: what it returns on some path
/// is read from a container that outlives the call (an attribute of the method's receiver, an
/// attribute of a module global such as a class, or a module global) and is named as a cache or
/// memo ([`is_memo_name`]), under a key derived from its arguments, where the function also
/// stores into that container, under the same key, a value computed from them, and a later call
/// with the same arguments gets the kept object ([`reused`]): a store is followed on some path
/// by a `return`, and the read is reached from the entry on some path, with no store before it
/// and no change dropping the key (`clear()`, `del`, `pop`, a rebinding) on either.
///
/// The name decides because the code does not: a get-or-create registry, a pool, or a
/// singleton holder has the same shape as a memo, and its callers are meant to change the
/// objects it hands out.
///
/// Not a memo: a container the function only reads (a cache object's accessor), one it fills
/// with a new object built from none of its arguments or with an argument as it is (a registry
/// of state the callers share on purpose), one it clears or rebinds before every read or after
/// every store (a container made per call), a key derived from none of the arguments, and
/// returns that only copy the kept value. `receiver` says whether the first parameter is the
/// method's `self` / `cls`; `returned` is [`crate::readonly::returned_values`], and `class_of`
/// the class of a value's inferred type. Past the function's budget, none.
pub(crate) fn hand_memo<'t>(
    shape: &FnShape<'_>,
    live: &crate::ownership::Live,
    receiver: bool,
    returned: &FxHashMap<VarId, ReturnStep>,
    class_of: impl Fn(VarId) -> Option<&'t str>,
) -> Option<MemoFound> {
    let f = shape.f;
    // Most functions return no item of a container.
    let mut reads: Vec<(VarId, ContainerRead)> = returned
        .keys()
        .filter_map(|v| Some((*v, container_read(shape, *v)?)))
        .collect();
    if reads.is_empty() {
        return None;
    }
    reads.sort_by_key(|(v, _)| shape.inst(*v).map(|i| i.span));
    let key_params: FxHashSet<VarId> = f
        .params
        .iter()
        .skip(usize::from(receiver))
        .map(|p| p.var)
        .collect();
    if key_params.is_empty() {
        return None;
    }
    let mut objects: FxHashMap<VarId, u32> = FxHashMap::default();
    if receiver {
        objects.extend(self_vars(f).into_iter().map(|v| (v, RECEIVER)));
    }
    let mut globals: Vec<&str> = Vec::new();
    let mut containers: Vec<(VarId, Held<'_>)> = Vec::new();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::LoadGlobal { dst, name, .. } = &inst.kind {
            let n = globals.iter().position(|g| *g == name).unwrap_or_else(|| {
                globals.push(name);
                globals.len() - 1
            });
            objects.insert(*dst, u32::try_from(n + 1).unwrap_or(GLOBAL_CONTAINER - 1));
            containers.push((*dst, (GLOBAL_CONTAINER, name.as_str())));
        }
    }
    let alias = holders(shape, &objects, &containers);
    let reads: Vec<MemoRead<'_>> = reads
        .into_iter()
        .filter_map(|(value, (at, container, key, _))| {
            let held = *alias.get(&container)?;
            is_memo_name(held.1).then_some(MemoRead {
                value,
                at,
                container,
                held,
                key,
            })
        })
        .collect();
    if reads.is_empty() {
        return None;
    }
    let budget = Budget::of_function("cache_flow::hand_memo", f);
    let derived = derived_from(shape, &budget, &key_params)?;
    // A result computed from the arguments (`Schema(raw)`, `{"name": key}`), not an argument as
    // it is nor a new object built from none of them (`[]`, `State()`).
    let computed =
        |v: VarId| derived.contains(&v) && !matches!(shape.def(shape.copy_root(v)), Def::Param);
    let writes = memo_writes(shape, &objects, &alias);
    let fills: Vec<MemoFill<'_>> = writes
        .iter()
        .filter_map(|w| {
            let (MemoChange::Store { key, value } | MemoChange::Default { key, value }) = w.change
            else {
                return None;
            };
            (derived.contains(&key) && computed(value)).then_some(MemoFill {
                container: w.container?,
                held: w.held,
                key,
                value,
                at: w.at,
            })
        })
        .collect();
    let hits: Vec<(&MemoRead<'_>, Shared)> = reads
        .iter()
        .filter(|r| {
            derived.contains(&r.key) && reused(shape, live, &budget, &alias, &writes, &fills, r)
        })
        .filter_map(|r| {
            let shared = returned.get(&r.value)?.apply(Shared::produced(true));
            shared.object.then_some((r, shared))
        })
        .collect();
    let (first, _) = hits.first()?;
    let held = first.held;
    let stored: Vec<&MemoFill<'_>> = fills.iter().filter(|w| w.held == held).collect();
    let shared = (hits.iter().filter(|(r, _)| r.held == held).map(|(_, s)| *s))
        .chain(
            stored
                .iter()
                .filter_map(|w| Some(returned.get(&w.value)?.apply(Shared::produced(true)))),
        )
        .fold(Shared::default(), Shared::join);
    let (holder, name) = held;
    let container = match holder {
        GLOBAL_CONTAINER => name.to_owned(),
        RECEIVER => format!("{}.{name}", f.params.first().map_or("self", |p| &p.name)),
        n => format!("{}.{name}", globals[n as usize - 1]),
    };
    // A builtin dict hands out the object stored under a key; another mapping may keep a copy
    // (a shelf pickles what it stores) or build a new object on each read.
    let dict = |v: VarId| {
        class_of(v).and_then(crate::readonly::ContainerFamily::level_of)
            == Some((ContainerKind::Dict, crate::readonly::FamilyLevel::Builtin))
    };
    let in_dict = (hits.iter().filter(|(r, _)| r.held == held)).all(|(r, _)| dict(r.container))
        && stored.iter().all(|w| dict(w.container));
    // The objects kept under the first hit's key: the values read there and those stored there.
    let kept = KeptUnder {
        held,
        alias: &alias,
        one_key: |k: VarId| same_key(shape, &budget, first.key, k),
        dict,
    };
    let exact = in_dict && every_return_kept(shape, live, &budget, &writes, &kept);
    Some(MemoFound {
        memo: HandMemo { container, shared },
        exact,
    })
}

/// Where `v` is read from a container under a key.
fn container_read(shape: &FnShape<'_>, v: VarId) -> Option<ContainerRead> {
    let Def::Inst(block, index) = shape.def(v) else {
        return None;
    };
    let at = (block, index);
    match &shape.f.block(block).insts[index as usize].kind {
        InstKind::SubscriptLoad {
            obj,
            index,
            is_slice: false,
            ..
        } => Some((at, *obj, *index, Lookup::Item)),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => match (method.as_str(), args.as_slice()) {
            ("get", [k]) => Some((at, *recv, *k, Lookup::Get)),
            ("get", [k, _]) => Some((at, *recv, *k, Lookup::GetOr)),
            ("setdefault", [k, _]) => Some((at, *recv, *k, Lookup::SetDefault)),
            _ => None,
        },
        _ => None,
    }
}

/// What a write of a container that outlives the call does to the objects it keeps.
#[derive(Clone, Copy)]
enum MemoChange {
    /// `c[k] = v`.
    Store { key: VarId, value: VarId },
    /// `c.setdefault(k, v)`: what `k` holds stays, else `v` is stored.
    Default { key: VarId, value: VarId },
    /// `del c[k]`, `c.pop(k)`.
    Remove { key: VarId },
    /// `c.clear()`, or a store or delete of the container itself (`self._cache = {}`, also a
    /// lazy one): a later read finds none of what was kept.
    Clear,
    /// Another change (`update`, `popitem`, `c.setdefault(k)`): it may replace or remove any
    /// kept object.
    Other,
}

/// A write of a container that outlives the call, at the instruction's block and index.
struct MemoWrite<'f> {
    held: Held<'f>,
    /// The variable holding the container, for a change made in place.
    container: Option<VarId>,
    at: (BlockId, u32),
    change: MemoChange,
}

/// The writes of the containers `alias` holds ([`write_ops`]), and the stores of a module global
/// itself.
fn memo_writes<'f>(
    shape: &FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
    alias: &Holders<'_, 'f>,
) -> Vec<MemoWrite<'f>> {
    let f = shape.f;
    let mut writes: Vec<MemoWrite<'f>> = write_ops(shape, objects, alias)
        .into_iter()
        .map(|(held, w, op, _)| {
            let inst = &f.block(w.block).insts[w.index as usize].kind;
            let (container, change) = match op {
                Some((container, method, _)) => (Some(container), memo_change(method, inst)),
                None => (None, MemoChange::Clear),
            };
            MemoWrite {
                held,
                container,
                at: (w.block, w.index),
                change,
            }
        })
        .collect();
    for bb in &f.blocks {
        for (index, inst) in bb.insts.iter().enumerate() {
            if let InstKind::StoreGlobal { name, .. } = &inst.kind {
                writes.push(MemoWrite {
                    held: (GLOBAL_CONTAINER, name.as_str()),
                    container: None,
                    at: (bb.id, u32::try_from(index).unwrap_or(u32::MAX)),
                    change: MemoChange::Clear,
                });
            }
        }
    }
    writes
}

/// The [`MemoChange`] of `inst`, which changes a container in place by `method`.
fn memo_change(method: &str, inst: &InstKind) -> MemoChange {
    let args: &[VarId] = match inst {
        InstKind::MethodCall {
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() => args,
        _ => &[],
    };
    match (method, inst, args) {
        (
            "__setitem__",
            InstKind::SubscriptStore {
                index,
                value,
                is_slice: false,
                ..
            },
            _,
        ) => MemoChange::Store {
            key: *index,
            value: *value,
        },
        ("__delitem__", InstKind::SubscriptDelete { index, .. }, _) => {
            MemoChange::Remove { key: *index }
        }
        ("pop", _, [key, ..]) => MemoChange::Remove { key: *key },
        ("setdefault", _, [key, value]) => MemoChange::Default {
            key: *key,
            value: *value,
        },
        ("clear", ..) => MemoChange::Clear,
        _ => MemoChange::Other,
    }
}

/// The call a part of [`reused`]'s path runs in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Call {
    /// The call that stored the value, after the store.
    Storing,
    /// A later call, from its entry.
    Later,
}

/// Whether the memo holds the key a later call reads, as far as the path tells ([`reused`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Present {
    Maybe,
    Yes,
    No,
}

/// What a write of the memo does on [`reused`]'s path.
#[derive(Clone, Copy)]
enum PathStep {
    /// A fill under another key: a later call reaching it returns what it stores.
    Fill,
    /// A store under the key, a fill or not: what the key holds is no earlier call's.
    Replace,
    /// `clear()`, a store or delete of the container, `del` or `pop` of the key: it is gone.
    Drop,
}

/// Whether a later call returns at `read` what an earlier call stored under its key: a path
/// leads from a fill of `fills` under that key through the rest of the call to a `return`, and
/// from the entry of a later call to the read. Neither part passes a store under the key, nor
/// the first a change of `writes` that drops it (`clear()`, a store or delete of the container,
/// `del` or `pop` of the key); the later call's part passes no other fill before the read, and
/// finds the key there unless a drop or an `in` / `not in` test of the container says it is
/// missing (a test contradicting what the path found is not taken). A conditional eviction
/// leaves such a path, an invalidation on every path none. Blocks are left along live edges and
/// their exception edge, a block stopping the path only through the latter; each block is
/// visited once per call and finding, the fill's own block also from the fill.
fn reused(
    shape: &FnShape<'_>,
    live: &crate::ownership::Live,
    budget: &Budget,
    alias: &Holders<'_, '_>,
    writes: &[MemoWrite<'_>],
    fills: &[MemoFill<'_>],
    read: &MemoRead<'_>,
) -> bool {
    let f = shape.f;
    let under_key = |key: VarId| same_key(shape, budget, key, read.key);
    let mut steps: FxHashMap<BlockId, Vec<(u32, PathStep)>> = FxHashMap::default();
    for w in writes.iter().filter(|w| w.held == read.held) {
        let step = match w.change {
            MemoChange::Store { key, .. } if under_key(key) => PathStep::Replace,
            MemoChange::Clear => PathStep::Drop,
            MemoChange::Remove { key } if under_key(key) => PathStep::Drop,
            _ if fills.iter().any(|x| x.at == w.at) => PathStep::Fill,
            _ => continue,
        };
        steps.entry(w.at.0).or_default().push((w.at.1, step));
    }
    for at in steps.values_mut() {
        at.sort_by_key(|(i, _)| *i);
    }
    // The edges of an `in` / `not in` test of the key in the container, with what each finds.
    let mut tested: FxHashMap<(BlockId, BlockId), Present> = FxHashMap::default();
    for bb in &f.blocks {
        if let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = bb.terminator
            && let Some(InstKind::Compare { op, lhs, rhs, .. }) = shape.inst(cond).map(|i| &i.kind)
            && matches!(op, CompareOpKind::In | CompareOpKind::NotIn)
            && alias.get(rhs) == Some(&read.held)
            && under_key(*lhs)
        {
            let (then, other) = match op {
                CompareOpKind::In => (Present::Yes, Present::No),
                _ => (Present::No, Present::Yes),
            };
            tested.insert((bb.id, then_bb), then);
            tested.insert((bb.id, else_bb), other);
        }
    }
    // What the key's holding is after the writes of `b` from index `from` up to `until`, or
    // none when one of them stops the path.
    let pass = |b: BlockId, call: Call, from: u32, until: u32, mut present: Present| {
        let at = steps.get(&b).into_iter().flatten();
        for (_, step) in at.filter(|(i, _)| (from..until).contains(i)) {
            match (call, step) {
                (Call::Later, PathStep::Drop) => present = Present::No,
                (Call::Storing, PathStep::Fill) => {}
                _ => return None,
            }
        }
        Some(present)
    };
    let starts = fills
        .iter()
        .filter(|w| w.held == read.held && under_key(w.key))
        .map(|w| (w.at.0, Call::Storing, w.at.1 + 1, Present::Maybe))
        .collect::<Vec<_>>();
    let entry = f.blocks.first().map(|b| b.id);
    let (block, index) = read.at;
    let found = walk::reach(
        budget,
        starts,
        |(b, call, from, present), next| {
            let bb = f.block(b);
            if let Some(out) = pass(b, call, from, u32::MAX, present) {
                for s in bb.terminator.successors() {
                    let holding = match (call, tested.get(&(b, s))) {
                        (Call::Storing, _) => Present::Maybe,
                        (Call::Later, None) => out,
                        (Call::Later, Some(&t)) if t != out && out != Present::Maybe => continue,
                        (Call::Later, Some(&t)) => t,
                    };
                    if live.edge(b, s) {
                        next.push((s, call, 0, holding));
                    }
                }
                if call == Call::Storing && matches!(bb.terminator, Terminator::Return(_)) {
                    next.extend(entry.map(|e| (e, Call::Later, 0, Present::Maybe)));
                }
            }
            next.extend(bb.exc_target.map(|s| (s, call, 0, present)));
        },
        |(b, call, from, present)| {
            // A `setdefault` read is its own fill: it reads before it stores.
            let at_read = pass(b, call, from, index, present);
            if call == Call::Later && b == block && at_read.is_some_and(|p| p != Present::No) {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    found == Answer::Known(Some(()))
}

/// The objects a memo keeps under one key, by how a function reaches them: through `alias`, a
/// variable holding the container `held`, under a key `one_key` accepts, in a container `dict`
/// types a builtin dict.
struct KeptUnder<'a, 'f, K, D> {
    held: Held<'f>,
    alias: &'a Holders<'a, 'f>,
    one_key: K,
    dict: D,
}

/// Whether every return a run can reach hands out, when it returns, an object the memo `kept`
/// holds under its key: on each path back from the return, through copies and phis along live
/// edges, a store of the value there or the value's own read from there (not `.get(k, d)`)
/// comes before any other change of the container among `writes` (a `setdefault`, and a store
/// of the value under another key, drop nothing kept). A value defined otherwise, a parameter,
/// and a path entering by an exception edge hand out another object. Each block is visited once
/// per value.
fn every_return_kept<K: Fn(VarId) -> bool, D: Fn(VarId) -> bool>(
    shape: &FnShape<'_>,
    live: &crate::ownership::Live,
    budget: &Budget,
    writes: &[MemoWrite<'_>],
    kept: &KeptUnder<'_, '_, K, D>,
) -> bool {
    let f = shape.f;
    let mut returned = Vec::new();
    for b in f.blocks.iter().filter(|b| live.block(b.id)) {
        match b.terminator {
            Terminator::Return(Some(v)) => returned.push((b.id, shape.copy_root(v))),
            Terminator::Return(None) => return false,
            _ => {}
        }
    }
    let mut changes: FxHashMap<BlockId, Vec<&MemoWrite<'_>>> = FxHashMap::default();
    for w in writes.iter().filter(|w| w.held == kept.held) {
        changes.entry(w.at.0).or_default().push(w);
    }
    for at in changes.values_mut() {
        at.sort_by_key(|w| w.at.1);
    }
    let read_there = |v: VarId| {
        container_read(shape, v).is_some_and(|(_, container, key, lookup)| {
            kept.alias.get(&container) == Some(&kept.held)
                && lookup != Lookup::GetOr
                && (kept.one_key)(key)
                && (kept.dict)(container)
        })
    };
    let entry = f.blocks.first().map(|b| b.id);
    let walked = walk::reach(
        budget,
        returned,
        |(b, v), next| match shape.def(v) {
            Def::Phi(at, i) if at == b => {
                let phi = &f.block(b).phis[i as usize];
                let live_in = phi.incoming.iter().filter(|(from, _)| live.edge(*from, b));
                next.extend(live_in.map(|(from, v)| (*from, shape.copy_root(*v))));
            }
            _ => {
                let preds = shape.preds(b).iter().filter(|p| live.edge(**p, b));
                next.extend(preds.map(|p| (*p, v)));
            }
        },
        |(b, v)| {
            let defined = match shape.def(v) {
                Def::Inst(at, i) if at == b => Some(i),
                _ => None,
            };
            let after = changes.get(&b).into_iter().flatten().rev();
            for w in after.take_while(|w| defined.is_none_or(|d| w.at.1 > d)) {
                let stored_under = match w.change {
                    MemoChange::Store { key, value } if shape.copy_root(value) == v => Some(key),
                    _ => None,
                };
                if stored_under
                    .is_some_and(|key| (kept.one_key)(key) && w.container.is_some_and(&kept.dict))
                {
                    return Visit::Prune;
                }
                let neutral = matches!(w.change, MemoChange::Default { .. });
                if stored_under.is_none() && !neutral {
                    return Visit::Stop(());
                }
            }
            if defined.is_some() {
                return if read_there(v) {
                    Visit::Prune
                } else {
                    Visit::Stop(())
                };
            }
            let by_exception = (shape.preds(b).iter())
                .any(|p| live.block(*p) && f.block(*p).exc_target == Some(b));
            if Some(b) == entry || by_exception {
                Visit::Stop(())
            } else {
                Visit::Expand
            }
        },
    );
    walked == Answer::Known(None)
}

/// The values derived from `params`: they themselves, and every value an instruction or a phi
/// computes from one (`id(raw)`, `(a, b)`, `name.lower()`), each reached once. Past `budget`,
/// none.
fn derived_from(
    shape: &FnShape<'_>,
    budget: &Budget,
    params: &FxHashSet<VarId>,
) -> Option<FxHashSet<VarId>> {
    let f = shape.f;
    let mut derived: FxHashSet<VarId> = FxHashSet::default();
    let walked = walk::reach(
        budget,
        params.iter().copied(),
        |v, next| {
            next.extend(shape.readers(v).iter().filter_map(|u| match *u {
                Use::Inst(b, i) => f.block(b).insts[i as usize].kind.dst(),
                Use::Phi(b, i) => Some(f.block(b).phis[i as usize].dst),
                Use::Terminator(_) => None,
            }));
        },
        |v| {
            derived.insert(v);
            Visit::<()>::Expand
        },
    );
    (!walked.is_open()).then_some(derived)
}

/// One block of a method: its normal control flow and the points that invalidate or read a
/// cached property, by instruction index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowBlock {
    pub succs: Vec<BlockId>,
    /// The block ends in `return`.
    pub returns: bool,
    /// Where an exception raised in the block continues (`None`: it leaves the method).
    pub exc_target: Option<BlockId>,
    /// Where an exception may leave the block for [`Self::exc_target`], or the method where the
    /// block has none, each as the index of the first instruction it has not run, in order: an
    /// instruction that may raise (a call also the one after it, as it may raise after doing
    /// part of what it does, and a `self` call or a project call on another receiver only that
    /// one unless it unpacks its arguments: what the walk takes it to leave where it raises
    /// covers a raise before its first instruction, while an attribute load of the instance that
    /// runs a getter raises before it stores anything), the block's end for a `raise`, and
    /// the instruction after a removal of an entry (`del self.<name>`, a removal from
    /// `self.__dict__`), which raises only when the entry is absent, so that the entry is gone
    /// after it either way. Loading the instance's own `__dict__` does not raise: the class
    /// keeps its cached values there. Nor does loading the function a project call runs. Of
    /// points with no event or write of the method between them, only the first is kept: the
    /// entry holds the same at each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raises: Vec<u32>,
    pub events: Vec<(u32, CacheEvent)>,
    /// The names whose entries `self.__dict__` lacks whenever the block is entered, before its
    /// first instruction: the items of a loop over string constants that removes the entry of
    /// each, in the block only its running out of items reaches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_on_entry: Vec<u32>,
    /// Those of [`Self::removed_on_entry`] whose loop body may store a value back under one of
    /// its names (`self.__dict__.update(other)` after the removal): the entry may hold that
    /// value, which no getter computed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stored_on_entry: Vec<u32>,
    /// The successor the block's branch enters only where `self.__dict__` lacks the entry of a
    /// name, with the name: the false side of `"<name>" in self.__dict__` or
    /// `"<name>" in vars(self)`, the true side of `not in`. Nothing is cached under the name
    /// along that edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacks_along: Option<(BlockId, u32)>,
}

/// What one instruction does to the cached properties of the method's own instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheEvent {
    /// `del self.<name>` (a name index).
    DeleteAttr(u32),
    /// Reading `self.<name>` at the span: a cached property named so computes its value again
    /// when the entry is gone.
    LoadAttr(u32, Span),
    /// Removing the entry of a constant key from `self.__dict__` (`del self.__dict__[k]`,
    /// `.pop(k)`, `.__delitem__(k)`), with the key as a literal or a `Final` string constant.
    RemoveEntry(u32),
    /// `self.__dict__.clear()`.
    ClearDict,
    /// A store in `self.__dict__` that may put a value under the name (a name index): an item
    /// store or `setdefault` under a key naming it, or `update` with it as a keyword or among
    /// the keys heki lists for its mapping ([`stores::namespace_op`]).
    StoresEntry(u32),
    /// A store in `self.__dict__` under keys heki cannot list (`self.__dict__.update(other)`).
    StoresAnyEntry,
    /// A call whose call site has a `self` receiver: what it does is in its callees' summaries.
    SelfCall(Span),
    /// A point that may remove or replace the value kept under a name (a name index) in some
    /// object's `__dict__` ([`KeptRemovalKind::Named`]).
    MayRemove(u32),
    /// A point that may remove or replace any kept value ([`KeptRemovalKind::Any`],
    /// [`KeptRemovalKind::Suspends`]).
    MayRemoveAny,
    /// A project call at the point that no `SelfCall` event stands for (another receiver, a
    /// property getter a read of `self.<name>` runs), or a step of iterating what the project
    /// generators called at the span return: what it removes is in its callees' summaries.
    Calls(Span),
}

impl CacheFlow {
    pub fn name(&self, index: u32) -> &str {
        &self.names[index as usize]
    }

    /// The method's own writes of `self.<attr>`, in source order.
    pub fn writes_of<'s>(&'s self, attr: &'s str) -> impl Iterator<Item = &'s SelfAttrWrite> {
        self.writes
            .iter()
            .filter(move |w| self.name(w.attr) == attr)
    }

    /// The names the method may store a value under in its own instance's `__dict__`, which no
    /// getter computed (`*`: keys heki cannot list): a store in the namespace or of an attribute
    /// under a name heki cannot list ([`OwnInstance::entry_store`]), a write that rebinds the
    /// attribute ([`Self::storing`]), and a removal loop that may store a value back
    /// ([`FlowBlock::stored_on_entry`]).
    pub fn stored_names(&self) -> impl Iterator<Item = &str> {
        let stores =
            (self.blocks.iter().flat_map(|b| &b.events)).filter_map(|&(_, event)| match event {
                CacheEvent::StoresEntry(name) => Some(self.name(name)),
                CacheEvent::StoresAnyEntry => Some("*"),
                _ => None,
            });
        let stored_back =
            (self.blocks.iter().flat_map(|b| &b.stored_on_entry)).map(|&name| self.name(name));
        let rebinds = (self.writes.iter().zip(self.storing()))
            .filter(|(_, stores)| *stores)
            .map(|(w, _)| self.name(w.attr));
        stores.chain(stored_back).chain(rebinds)
    }

    /// For each of [`Self::writes`], whether it may put a value under its attribute's name: it
    /// rebinds the attribute and deletes nothing (`del self.<name>` rebinds it too, and leaves
    /// its entry absent).
    fn storing(&self) -> Vec<bool> {
        let deletes: FxHashSet<(BlockId, u32, u32)> = (self.blocks.iter().zip(0..))
            .flat_map(|(block, b)| {
                (block.events.iter()).filter_map(move |&(index, event)| match event {
                    CacheEvent::DeleteAttr(name) => Some((BlockId(b), index, name)),
                    _ => None,
                })
            })
            .collect();
        (self.writes.iter())
            .map(|w| w.rebinds && !deletes.contains(&(w.block, w.index, w.attr)))
            .collect()
    }

    /// The flow of the method definition `f` that writes no `self` attribute, removes and stores
    /// no entry, and makes no `self` call ([`cache_flow`] has none for it), for the join with a
    /// definition of its name that has a flow: it returns holding every entry as it was, where it
    /// returns normally at all, and raises holding them as they were, where it may raise at all (a
    /// body that only raises, `raise NotImplementedError`, adds no path to a return but one to the
    /// caller's handler). `None` for a body that does neither.
    pub(crate) fn keeping(f: &IrFunction) -> Option<Self> {
        let returns = (f.blocks.iter()).any(|b| matches!(b.terminator, Terminator::Return(_)));
        let raises = (f.blocks.iter()).any(|b| {
            matches!(b.terminator, Terminator::Raise(_))
                || b.insts.iter().any(|i| i.kind.may_raise())
        });
        ((is_method(f) || is_plain_function(f)) && (returns || raises)).then(|| Self {
            names: Vec::new(),
            writes: Vec::new(),
            blocks: vec![FlowBlock {
                returns,
                raises: if raises { vec![0] } else { Vec::new() },
                ..FlowBlock::default()
            }],
        })
    }

    /// The attributes the method initializes lazily (a write of
    /// [`SelfAttrWrite::lazy_init`]).
    pub fn lazily_initialized(&self) -> impl Iterator<Item = &str> {
        self.writes
            .iter()
            .filter(|w| w.lazy_init)
            .map(|w| self.name(w.attr))
    }
}

/// The `MUT101` facts of `f` (`None` for a method that writes no `self` attribute, removes or
/// stores no entry of its own instance's `__dict__`, makes no `self` call, and hands its instance
/// to no project function while `kept` is known, and for a function defined outside a class
/// that removes no entry of the object its first parameter binds, its own instance). `sites` are
/// the function's call sites, `types` its inferred values, and `kept` the points of it that may
/// remove a kept value (`None` unless [`crate::OptInFacts::kept_values`]).
pub(crate) fn cache_flow(
    shape: &FnShape<'_>,
    key: &FuncKey,
    sites: &[CallSite],
    tcx: &TypeCtx<'_>,
    types: &FxHashMap<VarId, Val>,
    kept: Option<&[KeptPoint]>,
) -> Option<CacheFlow> {
    let f = shape.f;
    let own = OwnInstance::of(f, types);
    let removes = || own.removes_an_entry(f, key_names(shape, tcx, types));
    let writes = if is_method(f) {
        attr_write_ops(shape, &self_objects(f), &[])
    } else if is_plain_function(f) && removes() {
        // A helper handed an instance (`invalidate(self)`): what its callers read of it is
        // what it leaves of the entries of that instance.
        attr_write_ops(shape, &self_objects(f), &[])
    } else {
        return None;
    };
    // A `self` call may remove an entry, and so may a project function handed the instance:
    // a read after it computes the value again.
    let calls = || {
        (sites.iter()).any(|s| {
            &s.caller == key
                && (s.recv_is_self || (kept.is_some() && crate::callgraph::hands_instance(s)))
        })
    };
    if writes.is_empty() && !removes() && !calls() && !own.stores_an_entry(tcx, shape) {
        return None;
    }
    let mut names = Names::default();
    let mut writes: Vec<SelfAttrWrite> = writes
        .into_iter()
        .map(|((_, attr), w, op, key)| SelfAttrWrite {
            attr: names.index(attr),
            kept: kept.and_then(|_| KeptWrite::of(key, op, types)),
            ..w
        })
        .collect();
    // The collection reuses the buffer of the larger tuples it maps from; the index keeps the
    // flow for the whole run.
    writes.shrink_to_fit();
    let mut blocks = flow_blocks(shape, key, sites, tcx, kept, &own, &mut names);
    first_raise_of_each_run(&mut blocks, &writes);
    Some(CacheFlow {
        names: names.list,
        writes,
        blocks,
    })
}

/// Whether `f` is a method a class body defines, which may have a cache flow ([`cache_flow`]).
pub(crate) fn is_method(f: &IrFunction) -> bool {
    !f.is_class_body && !f.is_module_body && f.owner_class_qualname.is_some()
}

/// Whether `f` is a function defined outside a class, whose own instance is the object its
/// first parameter binds ([`crate::EffectSummary::invalidates_cached`]).
pub(crate) fn is_plain_function(f: &IrFunction) -> bool {
    !f.is_class_body && !f.is_module_body && f.owner_class_qualname.is_none()
}

impl KeptWrite {
    /// The facts of a write with the literal key `key` and the in-place op `op` (`None` when it
    /// has neither).
    fn of(
        key: Option<String>,
        op: Option<InPlaceOp<'_>>,
        types: &FxHashMap<VarId, Val>,
    ) -> Option<Box<Self>> {
        let change = op.and_then(|op| in_place_change(op, types));
        (key.is_some() || change.is_some()).then(|| Box::new(Self { key, change }))
    }
}

/// [`KeptWrite::change`]: the in-place write `op` changes, through one of its changing
/// methods or an item store or delete, the builtin `list`, `dict`, or `set` its receiver holds
/// by the function's types.
fn in_place_change(op: InPlaceOp<'_>, types: &FxHashMap<VarId, Val>) -> Option<InPlaceChange> {
    let (recv, method, by_name) = op;
    let kind = match types.get(&recv)? {
        Val::Inst(class, _) => ContainerKind::ALL
            .into_iter()
            .find(|k| k.class() == class.as_str())?,
        _ => return None,
    };
    let changes = if by_name {
        kind.mutator(method)
    } else {
        kind.takes_item_stores()
    };
    changes.then(|| InPlaceChange {
        kind,
        method: method.to_owned(),
        by_name,
    })
}

#[derive(Default)]
struct Names {
    list: Vec<String>,
    index: FxHashMap<String, u32>,
}

impl Names {
    fn index(&mut self, name: &str) -> u32 {
        if let Some(&i) = self.index.get(name) {
            return i;
        }
        let i = u32::try_from(self.list.len()).unwrap_or(u32::MAX);
        self.list.push(name.to_owned());
        self.index.insert(name.to_owned(), i);
        i
    }
}

/// The variables of a method that hold its own instance or that instance's `__dict__`, with the
/// method's inferred values they were found by.
struct OwnInstance<'t> {
    /// The method's `self` ([`self_vars`]).
    self_vars: FxHashSet<VarId>,
    /// `self.__dict__` and `vars(self)`, through copies.
    dicts: FxHashSet<VarId>,
    types: &'t FxHashMap<VarId, Val>,
}

impl<'t> OwnInstance<'t> {
    fn of(f: &IrFunction, types: &'t FxHashMap<VarId, Val>) -> Self {
        let self_vars = self_vars(f);
        let dicts = aliases_of(
            f,
            f.blocks
                .iter()
                .flat_map(|b| &b.insts)
                .filter_map(|i| namespace_load(&i.kind, |v| types.get(&v)))
                .filter(|(_, obj)| self_vars.contains(obj))
                .map(|(dst, _)| dst),
        );
        Self {
            self_vars,
            dicts,
            types,
        }
    }

    /// Whether `f` removes an entry of its instance's `__dict__` ([`Self::removal`]).
    fn removes_an_entry(&self, f: &IrFunction, key_name: impl Fn(VarId) -> Option<String>) -> bool {
        (f.blocks.iter().flat_map(|b| &b.insts)).any(|i| self.removal(&i.kind, &key_name).is_some())
    }

    /// Whether `shape`'s function stores a value in its instance's `__dict__`
    /// ([`Self::entry_store`]).
    fn stores_an_entry(&self, tcx: &TypeCtx<'_>, shape: &FnShape<'_>) -> bool {
        (shape.f.blocks.iter().flat_map(|b| &b.insts))
            .any(|i| self.entry_store(tcx, shape, &i.kind).is_some())
    }

    /// The attribute of the instance `kind` reads, which runs the getter of a property named so
    /// where its entry is absent: `self.<name>`, `getattr(self, name)`, `hasattr(self, name)`
    /// and `object.__getattribute__(self, name)` (`Some(None)`: under a name heki cannot read).
    /// The namespace itself (`self.__dict__`) is no attribute a property reads.
    fn read_of<'k>(&self, shape: &FnShape<'k>, kind: &'k InstKind) -> Option<Option<&'k str>> {
        let name = match self.read_target(kind)? {
            Ok(attr) => Some(attr),
            Err(key) => shape.str_const(key),
        };
        (name != Some("__dict__")).then_some(name)
    }

    /// The attribute of the instance `kind` reads ([`Self::read_of`]): its name, or the variable
    /// holding the name a call passes.
    fn read_target<'k>(&self, kind: &'k InstKind) -> Option<Result<&'k str, VarId>> {
        match kind {
            InstKind::AttrLoad { obj, attr, .. } => {
                self.self_vars.contains(obj).then_some(Ok(attr.as_str()))
            }
            _ => {
                let fqns = [
                    "builtins.getattr",
                    "builtins.hasattr",
                    "builtins.object.__getattribute__",
                ];
                let (_, _, args) = plain_call(kind, &fqns, |v| self.types.get(&v))?;
                let (obj, key) = args.first().zip(args.get(1))?;
                self.self_vars.contains(obj).then_some(Err(*key))
            }
        }
    }

    /// What `kind` removes from the instance's `__dict__`: the entry of a name, however the
    /// deletion of the attribute is spelled (`del self.<name>`, `delattr(self, name)`,
    /// `object.__delattr__(self, name)`, [`stores::attr_op`]) or removed from the namespace
    /// (`del self.__dict__[k]`, `.pop(k)`, `.__delitem__(k)`), or every entry
    /// (`self.__dict__.clear()`). `key_name` reads a name from a variable.
    fn removal(
        &self,
        kind: &InstKind,
        key_name: &impl Fn(VarId) -> Option<String>,
    ) -> Option<OwnRemoval> {
        let named = |v: VarId| {
            key_name(v).map_or(stores::AttrName::Unknown, |k| {
                stores::AttrName::Named(std::borrow::Cow::Owned(k))
            })
        };
        if let Some(stores::AttrOp::Delete { obj, name }) =
            stores::attr_op(kind, |v| self.types.get(&v), named)
            && self.self_vars.contains(&obj)
        {
            return Some(OwnRemoval::Attr(match name {
                stores::AttrName::Named(name) => Some(name.into_owned()),
                _ => None,
            }));
        }
        match kind {
            InstKind::SubscriptDelete { obj, index, .. } if self.dicts.contains(obj) => {
                Some(OwnRemoval::Entry(key_name(*index)))
            }
            InstKind::MethodCall {
                recv, method, args, ..
            } if self.dicts.contains(recv) => match method.as_str() {
                "clear" => Some(OwnRemoval::All),
                "pop" | "__delitem__" => {
                    Some(OwnRemoval::Entry(args.first().and_then(|a| key_name(*a))))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The successor of the branch `bb` ends with that only a `None` instance enters (the true
    /// side of `obj is None`, the false side of `obj is not None`): a method's `self` is never
    /// `None`, nor the instance a call hands a function's first parameter, which the facts of its
    /// own instance are read for ([`crate::EffectSummary::invalidates_cached`]).
    fn none_side(&self, shape: &FnShape<'_>, bb: &heki_ir::BasicBlock) -> Option<BlockId> {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &bb.terminator
        else {
            return None;
        };
        let InstKind::Compare { op, lhs, rhs, .. } = &shape.inst(shape.copy_root(*cond))?.kind
        else {
            return None;
        };
        let none = |v: VarId| {
            matches!(
                shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::Const {
                    literal: ConstLiteral::None,
                    ..
                })
            )
        };
        let instance = |v: &VarId| self.self_vars.contains(v);
        let tests = (instance(lhs) && none(*rhs)) || (instance(rhs) && none(*lhs));
        match op {
            CompareOpKind::Is if tests => Some(*then_bb),
            CompareOpKind::IsNot if tests => Some(*else_bb),
            _ => None,
        }
    }

    /// The edge of the branch `bb` ends with along which `self.__dict__` lacks the entry of a
    /// name ([`FlowBlock::lacks_along`]), as the block it enters and the name. The test tells
    /// what the namespace holds at the branch only where it is evaluated in `bb` with nothing
    /// after it that may run code: a read of the property between them (`cached = "data" in
    /// self.__dict__`, then `self.data`, then `if cached:`) computes the entry again.
    fn lacking_along(
        &self,
        shape: &FnShape<'_>,
        bb: &heki_ir::BasicBlock,
        key_name: impl Fn(VarId) -> Option<String>,
    ) -> Option<(BlockId, String)> {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &bb.terminator
        else {
            return None;
        };
        let Def::Inst(tested_in, at) = shape.def(shape.copy_root(*cond)) else {
            return None;
        };
        let after = bb.insts.get(at as usize + 1..).unwrap_or_default();
        if tested_in != bb.id || after.iter().any(|i| i.kind.may_raise()) {
            return None;
        }
        let InstKind::Compare { op, lhs, rhs, .. } = &bb.insts[at as usize].kind else {
            return None;
        };
        let lacking = match op {
            CompareOpKind::In => *else_bb,
            CompareOpKind::NotIn => *then_bb,
            _ => return None,
        };
        (self.dicts.contains(rhs))
            .then(|| key_name(*lhs))
            .flatten()
            .map(|name| (lacking, name))
    }
}

/// What an instruction removes from the method's own instance's `__dict__`
/// ([`OwnInstance::removal`]), with the name (`None`: one heki cannot read).
enum OwnRemoval {
    /// The deletion of an attribute.
    Attr(Option<String>),
    /// A removal from the namespace.
    Entry(Option<String>),
    All,
}

/// What the calls at one span leave of the entry of a cached property in the caller's instance
/// (`callgraph::call_leaves`): the `self` calls, and the project calls handed the instance
/// ([`EntryStep::Calls`]), as the walk of a cache flow reads them ([`Holds::after`]): in
/// [`returns_keeping`], and in `MUT101` and `MUT111`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CallLeaves {
    /// What the targets may return holding, joined.
    pub holding: ReturnsHolding,
    /// What the targets may hold where they raise, joined ([`raised_call`]).
    pub raised: ReturnsHolding,
    /// Some callee removes the entry on some path: nothing may be there after the call.
    pub removes: bool,
    /// Some callee reads the property, which computes the value where the entry is absent.
    pub reads: bool,
}

impl CallLeaves {
    /// What a call of a method that removes no entry leaves: the entry as it was, where it
    /// returns and where it raises.
    pub const KEEPS: Self = Self {
        holding: ReturnsHolding::KEPT,
        raised: ReturnsHolding::KEPT,
        removes: false,
        reads: false,
    };

    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self {
            holding: self.holding.join(other.holding),
            raised: self.raised.join(other.raised),
            removes: self.removes || other.removes,
            reads: self.reads || other.reads,
        }
    }

    /// The call removes the entry whenever it returns, as heki can tell: no target may return
    /// with the value from before (also one that may remain), and none leaves an open answer.
    pub fn removes_on_every_return(self) -> bool {
        self.removes && !self.holding.kept && !self.holding.may_remain && !self.holding.open
    }
}

/// What the entry under one name holds along a path of the walk of a cache flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hold {
    /// The value it held when the method was called (a value the getter computed before).
    Kept,
    /// Nothing: removed, and not read since.
    Absent,
    /// A value a read computed after the removal, with no write or call since.
    Computed,
    /// Such a value with a write or call since.
    Changed,
    /// What a `self` call heki cannot tell about left of the value from before the call: it may
    /// be there, but no exact claim stands on it.
    Open,
    /// A value a store under the name put there, which no getter computed.
    Stored,
    /// What a function handed the instance that may remove the entry left of the value from
    /// before the call ([`ReturnsHolding::may_remain`]): it may be there, but no exact claim
    /// stands on it, and unlike [`Self::Open`] no rule takes the call for a removal.
    MayRemain,
}

impl Hold {
    /// What a write or call that may change what the getter reads leaves.
    fn changed(self) -> Self {
        [
            Self::Kept,
            Self::Absent,
            Self::Changed,
            Self::Changed,
            Self::Open,
            Self::Stored,
            Self::MayRemain,
        ][self as usize]
    }

    /// What a read of the property leaves: it computes the value where the entry is absent.
    fn read(self) -> Self {
        [
            Self::Kept,
            Self::Computed,
            Self::Computed,
            Self::Changed,
            Self::Open,
            Self::Stored,
            Self::MayRemain,
        ][self as usize]
    }

    /// What a store that may put a value under the name leaves beside that value: an `update`
    /// may leave a value there in place, and an absent entry is filled.
    fn stored_over(self) -> Self {
        [
            Self::Kept,
            Self::Stored,
            Self::Computed,
            Self::Changed,
            Self::Open,
            Self::Stored,
            Self::MayRemain,
        ][self as usize]
    }

    /// What a `self` call heki cannot tell about leaves where it does not remove the entry: the
    /// value from before the call is open, and one the method computed may have changed, as
    /// [`Self::changed`].
    fn opened(self) -> Self {
        [
            Self::Open,
            Self::Absent,
            Self::Changed,
            Self::Changed,
            Self::Open,
            Self::Stored,
            Self::Open,
        ][self as usize]
    }

    /// What a function handed the instance that may remove the entry leaves where it does not:
    /// the value from before the call may remain, and one the method computed may have changed,
    /// as [`Self::changed`].
    fn may_remain(self) -> Self {
        [
            Self::MayRemain,
            Self::Absent,
            Self::Changed,
            Self::Changed,
            Self::Open,
            Self::Stored,
            Self::MayRemain,
        ][self as usize]
    }
}

/// The [`Hold`] the paths to a point may carry, as a set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Holds(u8);

impl Holds {
    const ALL: [Hold; 7] = [
        Hold::Kept,
        Hold::Absent,
        Hold::Computed,
        Hold::Changed,
        Hold::Open,
        Hold::Stored,
        Hold::MayRemain,
    ];

    pub fn of(held: Hold) -> Self {
        Self(1 << held as u8)
    }

    #[must_use]
    pub fn with(self, held: Hold) -> Self {
        Self(self.0 | Self::of(held).0)
    }

    pub fn each(self) -> impl Iterator<Item = Hold> {
        Self::ALL
            .into_iter()
            .filter(move |h| self.0 & Self::of(*h).0 != 0)
    }

    pub fn has(self, held: Hold) -> bool {
        self.0 & Self::of(held).0 != 0
    }

    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Each element mapped to a set by `f`, joined.
    fn map(self, f: impl Fn(Hold) -> Self) -> Self {
        self.each().fold(Self::default(), |out, h| out.join(f(h)))
    }

    /// The elements `on` says, joined.
    fn of_each(each: impl IntoIterator<Item = (bool, Hold)>) -> Self {
        (each.into_iter())
            .filter(|(on, _)| *on)
            .fold(Self::default(), |out, (_, h)| out.with(h))
    }

    /// Only the paths that may still hold every entry: walking every name at once
    /// ([`returns_keeping`]) follows a path only while each entry may be kept.
    fn of_every_entry(self) -> Self {
        Self(
            self.0
                & (Self::of(Hold::Kept).0 | Self::of(Hold::Open).0 | Self::of(Hold::MayRemain).0),
        )
    }

    /// A value a getter computed may be there: one from before (also one that may remain), one a
    /// read computed, or an open one.
    pub fn computed_possible(self) -> bool {
        [
            Hold::Kept,
            Hold::Computed,
            Hold::Changed,
            Hold::Open,
            Hold::MayRemain,
        ]
        .into_iter()
        .any(|h| self.has(h))
    }

    /// A read here may return a value it did not just compute, or one computed in the method
    /// that a write or call since may have made stale: a value from before (also one that may
    /// remain), an open one, one a store put there, or a changed one.
    pub fn stale_possible(self) -> bool {
        [
            Hold::Kept,
            Hold::Open,
            Hold::Stored,
            Hold::Changed,
            Hold::MayRemain,
        ]
        .into_iter()
        .any(|h| self.has(h))
    }

    /// What the entry may hold after `step` ([`EntryStep`]), `leaves` saying what the `self` call
    /// at a span leaves.
    #[must_use]
    pub fn after(self, step: EntryStep, leaves: impl Fn(Span) -> CallLeaves) -> Self {
        match step {
            EntryStep::Removes => self.map(|_| Self::of(Hold::Absent)),
            EntryStep::SelfCall(span) | EntryStep::Calls(span) => {
                let leaves = leaves(span);
                self.map(|h| after_call(h, leaves))
            }
            EntryStep::Reads => self.map(|h| Self::of(h.read())),
            EntryStep::Stores => self.map(|h| Self::of(Hold::Stored).with(h.stored_over())),
            EntryStep::StoresAny => self.map(|h| Self::of(h).with(Hold::Stored)),
            EntryStep::MayRead => self.map(|h| match h {
                Hold::Absent => Self::of(h).with(Hold::Open),
                _ => Self::of(h),
            }),
            EntryStep::Changes => self.map(|h| Self::of(h.changed())),
        }
    }

    /// What the entry may hold where an exception from `step` goes, `step` having raised partway:
    /// a call leaves what its targets may hold where they raise ([`raised_call`]). Any other
    /// step leaves what it leaves after it: a removal raises only when the entry is
    /// absent, and the others raise before they change it (the state before them is taken
    /// at their own index).
    #[must_use]
    pub fn raised(self, step: EntryStep, leaves: impl Fn(Span) -> CallLeaves) -> Self {
        match step {
            EntryStep::SelfCall(span) | EntryStep::Calls(span) => {
                let leaves = leaves(span);
                self.map(|h| raised_call(h, leaves))
            }
            _ => self.after(step, leaves),
        }
    }
}

/// What the entry under one name holds after a call that leaves `leaves`, along a path holding
/// `held` before it. A call heki cannot tell about leaves the value from before it open, and may
/// leave nothing ([`Hold::opened`]). A function handed the instance that may remove the entry
/// leaves it as it may remain, or nothing ([`Hold::may_remain`]). A call keeping the entry leaves
/// what was there (a value computed after a removal changed by the call, which also computes the
/// value where it is absent when it reads the property), and a call removing it leaves nothing or
/// what it put there again, whatever was there before.
fn after_call(held: Hold, leaves: CallLeaves) -> Holds {
    let kept = if leaves.reads { held.read() } else { held }.changed();
    let open = leaves.holding.open;
    let may_remain = leaves.holding.may_remain;
    Holds::of_each([
        (open, held.opened()),
        (may_remain, held.may_remain()),
        (open || may_remain, Hold::Absent),
        (leaves.holding.kept, kept),
        (leaves.removes, Hold::Absent),
        (leaves.holding.computed, Hold::Computed),
        (leaves.holding.changed, Hold::Changed),
        (leaves.holding.stored, Hold::Stored),
    ])
}

/// What the entry under one name may hold where a call that leaves `leaves` raised, along a
/// path holding `held` before it: what its targets may hold where they raise
/// ([`CallLeaves::raised`]). Where that is the value from before the call, it is what was there,
/// also changed by writes and calls done before the raise, and computed where a target reads the
/// property, also changed since. Nothing may be there where a target removes the entry, an
/// open answer leaves the value from before open, and the answer of a function handed the
/// instance that may remove the entry leaves it as it may remain.
fn raised_call(held: Hold, leaves: CallLeaves) -> Holds {
    let raised = leaves.raised;
    let read = (raised.kept && leaves.reads).then(|| held.read());
    Holds::of_each([
        (raised.kept, held),
        (raised.kept, held.changed()),
        (raised.open, held.opened()),
        (raised.may_remain, held.may_remain()),
        (
            raised.open || raised.may_remain || leaves.removes,
            Hold::Absent,
        ),
        (raised.computed, Hold::Computed),
        (raised.changed, Hold::Changed),
        (raised.stored, Hold::Stored),
    ])
    .join(Holds::of_each(
        read.into_iter()
            .flat_map(|r| [(true, r), (true, r.changed())]),
    ))
}

/// What one instruction of a cache flow does to the entry under one name: the first of what
/// its events and writes do, in this order ([`FlowSteps::of_block`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryStep {
    /// A removal of the entry (`del self.<name>`, a removal from `self.__dict__`, `clear()`).
    Removes,
    /// A `self` call: what it leaves is in its targets' summaries ([`CallLeaves`]).
    SelfCall(Span),
    /// A read of the property: its getter runs only where the entry is absent.
    Reads,
    /// A store that puts a value under the name (an item store or `update` naming it,
    /// `setdefault`, a write that rebinds `self.<name>`).
    Stores,
    /// A store in `self.__dict__` under keys heki cannot list: it may put a value under the
    /// name, or not.
    StoresAny,
    /// A read under another name in the walk of the entry a parameter names
    /// ([`crate::entry_named_by_param`]): a call passing that name makes it a read, which
    /// computes the value where the entry is absent, and heki cannot tell which name a call
    /// passes, so an absent entry may hold a value no claim stands on ([`Hold::Open`]).
    MayRead,
    /// A project call on another receiver or the getter of another property
    /// ([`CacheEvent::Calls`]): one handed the instance, whose targets may remove the entry of
    /// the parameter they bind it to, leaves the value from before as it may remain
    /// ([`Hold::MayRemain`], [`CallLeaves`]), and any other changes what the getter reads, as
    /// [`Self::Changes`].
    Calls(Span),
    /// Anything else that may change what the getter reads: a write of another attribute, a
    /// store or removal under another name, a removal that may be another object's
    /// ([`CacheEvent::MayRemove`]), and code heki cannot follow ([`CacheEvent::MayRemoveAny`]).
    Changes,
}

impl EntryStep {
    /// The place of the step among the things one instruction may do: an instruction that does
    /// several counts as the first of them (a read of `self.<name>` runs its getter, which is a
    /// call: the read decides).
    fn rank(self) -> u8 {
        match self {
            Self::Removes => 0,
            Self::SelfCall(_) => 1,
            Self::Reads => 2,
            Self::Stores => 3,
            Self::StoresAny => 4,
            Self::MayRead => 5,
            Self::Calls(_) => 6,
            Self::Changes => 7,
        }
    }

    /// The step `self` covers a write before it with: a removal, or a call that removes the
    /// entry whenever it returns ([`CallLeaves::removes_on_every_return`]).
    pub fn removes_on_every_path(self, leaves: impl Fn(Span) -> CallLeaves) -> bool {
        match self {
            Self::Removes => true,
            Self::SelfCall(span) | Self::Calls(span) => leaves(span).removes_on_every_return(),
            _ => false,
        }
    }
}

/// One event or write of a cache flow ([`FlowSteps`]).
#[derive(Clone, Copy)]
enum FlowItem {
    Event(CacheEvent),
    /// A write of `self.<attr>`, and whether it may put a value under the attribute's name
    /// ([`CacheFlow::storing`]).
    Write {
        attr: u32,
        stores: bool,
    },
}

impl FlowItem {
    /// What the item does to the entry under `name` ([`FlowSteps::of_block`]), `by_param` telling
    /// the names a parameter names ([`crate::entry_named_by_param`]).
    fn step(self, name: Option<u32>, by_param: impl Fn(u32) -> bool) -> Option<EntryStep> {
        let named = |n: u32| name.is_none_or(|name| name == n);
        Some(match self {
            Self::Event(CacheEvent::DeleteAttr(n) | CacheEvent::RemoveEntry(n)) if named(n) => {
                EntryStep::Removes
            }
            Self::Event(CacheEvent::ClearDict) => EntryStep::Removes,
            Self::Event(CacheEvent::LoadAttr(n, _)) => {
                return match name {
                    Some(name) if name == n => Some(EntryStep::Reads),
                    Some(name) if by_param(name) => Some(EntryStep::MayRead),
                    _ => None,
                };
            }
            Self::Event(CacheEvent::StoresEntry(n)) if name == Some(n) => EntryStep::Stores,
            Self::Event(CacheEvent::StoresAnyEntry) => EntryStep::StoresAny,
            Self::Event(CacheEvent::SelfCall(span)) => EntryStep::SelfCall(span),
            Self::Event(CacheEvent::Calls(span)) => EntryStep::Calls(span),
            Self::Write { attr, stores } if name == Some(attr) => {
                return stores.then_some(EntryStep::Stores);
            }
            Self::Event(
                CacheEvent::DeleteAttr(_)
                | CacheEvent::RemoveEntry(_)
                | CacheEvent::StoresEntry(_)
                | CacheEvent::MayRemove(_)
                | CacheEvent::MayRemoveAny,
            )
            | Self::Write { .. } => EntryStep::Changes,
        })
    }
}

/// The events and writes of each block of a cache flow, by instruction index in order, which
/// [`Self::of_block`] resolves for one name at a time: the one list both the summary
/// ([`returns_keeping`]) and `MUT101` / `MUT111` walk.
pub struct FlowSteps {
    blocks: Vec<Vec<(u32, FlowItem)>>,
    /// The names a parameter names ([`crate::entry_named_by_param`]).
    by_param: FxHashSet<u32>,
}

impl FlowSteps {
    pub fn of(flow: &CacheFlow) -> Self {
        let mut blocks: Vec<Vec<(u32, FlowItem)>> = (flow.blocks.iter())
            .map(|b| {
                (b.events.iter())
                    .map(|&(i, event)| (i, FlowItem::Event(event)))
                    .collect()
            })
            .collect();
        for (w, stores) in flow.writes.iter().zip(flow.storing()) {
            if let Some(block) = blocks.get_mut(w.block.0 as usize) {
                block.push((
                    w.index,
                    FlowItem::Write {
                        attr: w.attr,
                        stores,
                    },
                ));
            }
        }
        for block in &mut blocks {
            block.sort_by_key(|(i, _)| *i);
        }
        let by_param = (flow.names.iter().zip(0u32..))
            .filter(|(name, _)| crate::param_naming_entry(name).is_some())
            .map(|(_, i)| i)
            .collect();
        Self { blocks, by_param }
    }

    /// How many events and writes `block` has: what a visit of it costs.
    fn len(&self, block: usize) -> usize {
        self.blocks.get(block).map_or(0, Vec::len)
    }

    /// The steps of `block` for the entry under `name`, by instruction index in order: an index
    /// of [`CacheFlow::names`] (one the flow does not name sees only what every name sees), or
    /// `None` for every name at once, along which any removal ends the path. Each instruction
    /// that does something to the entry gives the first of what it does ([`EntryStep::rank`]).
    pub fn of_block(
        &self,
        block: usize,
        name: Option<u32>,
    ) -> impl Iterator<Item = (u32, EntryStep)> + '_ {
        let items = self.blocks.get(block).map_or(&[][..], Vec::as_slice);
        let mut next = 0;
        std::iter::from_fn(move || {
            while let Some(&(index, _)) = items.get(next) {
                let at_index = items[next..].iter().take_while(|(i, _)| *i == index);
                let count = at_index.clone().count();
                next += count;
                let by_param = |n: u32| self.by_param.contains(&n);
                let first = (at_index.filter_map(|(_, item)| item.step(name, by_param)))
                    .min_by_key(|step| step.rank());
                if let Some(step) = first {
                    return Some((index, step));
                }
            }
            None
        })
    }
}

/// What the entry under `name` holds where `block` starts, entered by paths holding `at`: after
/// the removal the block starts with ([`FlowBlock::removed_on_entry`]), nothing, or a value its
/// loop stored back. Every name at once (`None`) ends at any such removal.
fn entering(block: &FlowBlock, name: Option<u32>, at: Holds) -> Holds {
    let gone = &block.removed_on_entry;
    match name {
        None if !gone.is_empty() => Holds::default(),
        Some(n) if gone.contains(&n) => {
            let absent = at.map(|_| Holds::of(Hold::Absent));
            if block.stored_on_entry.contains(&n) {
                absent.map(|h| Holds::of(h).with(Hold::Stored))
            } else {
                absent
            }
        }
        _ => at,
    }
}

/// Carries `at`, what the entry under one name holds where `block` starts, through its steps
/// (`steps`, [`FlowSteps::of_block`]) with `after`, and returns what it holds at the block's end.
/// `enter` is called with where an exception goes from the block (its handler, `None` where it
/// leaves the method) and what the entry may hold at the points an exception may leave the block
/// from ([`FlowBlock::raises`]: after the steps before each, the step right before it as it is
/// where it raised partway, `raised`), and with each successor and what it holds at the block's
/// end (nothing along `lacks_to`, the edge along which the entry is absent:
/// [`FlowBlock::lacks_along`]).
fn through_block(
    block: &FlowBlock,
    steps: impl Iterator<Item = (u32, EntryStep)>,
    at: Holds,
    after: impl Fn(Holds, EntryStep) -> Holds,
    raised: impl Fn(Holds, EntryStep) -> Holds,
    lacks_to: Option<BlockId>,
    mut enter: impl FnMut(Option<BlockId>, Holds),
) -> Holds {
    let mut at = at;
    let mut steps = steps.peekable();
    let mut caught = Holds::default();
    for &point in &block.raises {
        while let Some((index, step)) = steps.next_if(|(i, _)| *i < point) {
            if index.saturating_add(1) == point {
                caught = caught.join(raised(at, step));
            }
            at = after(at, step);
        }
        caught = caught.join(at);
    }
    if !block.raises.is_empty() {
        enter(block.exc_target, caught);
    }
    let at = steps.fold(at, |at, (_, step)| after(at, step));
    for &succ in &block.succs {
        if lacks_to == Some(succ) {
            enter(Some(succ), after(at, EntryStep::Removes));
        } else {
            enter(Some(succ), at);
        }
    }
    at
}

/// What the entry under one name may hold in a cache flow ([`at_block_starts`]).
pub struct FlowHolds {
    /// Per block, what it may hold where the block starts. A block no path enters holds
    /// nothing.
    pub at_start: Vec<Holds>,
    /// What it may hold where an exception leaves the method.
    pub at_raise: Holds,
}

/// What the entry under `name` may hold where each block of `flow` starts (`steps`, its steps),
/// and where an exception leaves the method, as the method's start holds the value from before
/// ([`Hold::Kept`]): a reach over `(block, what the entry holds at its start)`, each pair carried
/// through the block ([`through_block`]), each visit of a block paying for its events and
/// writes. Open when the budget runs out: the blocks a path not walked enters may hold more.
pub fn at_block_starts(
    flow: &CacheFlow,
    steps: &FlowSteps,
    name: Option<u32>,
    budget: &Budget,
    after: impl Fn(Holds, EntryStep) -> Holds,
    raised: impl Fn(Holds, EntryStep) -> Holds,
) -> Answer<FlowHolds> {
    // A walk after the budget ran out builds nothing: the names of one flow share it.
    if budget.spent() {
        return Answer::Open;
    }
    let mut at_start = vec![Holds::default(); flow.blocks.len()];
    let mut at_raise = Holds::default();
    let starts: Vec<(usize, Hold)> = (flow.blocks.first().into_iter())
        .flat_map(|first| entering(first, name, Holds::of(Hold::Kept)).each())
        .map(|h| (0, h))
        .collect();
    let lacks_to = |block: &FlowBlock| match block.lacks_along {
        Some((to, lacking)) if name.is_none_or(|n| n == lacking) => Some(to),
        _ => None,
    };
    let next = |(b, held): (usize, Hold), out: &mut Vec<(usize, Hold)>| {
        let block = &flow.blocks[b];
        let _ = budget.take(steps.len(b));
        let enter = |s: Option<BlockId>, at: Holds| {
            let Some(s) = s else {
                at_raise = at_raise.join(at);
                return;
            };
            let s = s.0 as usize;
            let entered = flow.blocks.get(s).into_iter();
            out.extend(entered.flat_map(|b| entering(b, name, at).each().map(move |h| (s, h))));
        };
        let steps = steps.of_block(b, name);
        through_block(
            block,
            steps,
            Holds::of(held),
            &after,
            &raised,
            lacks_to(block),
            enter,
        );
    };
    let walked = walk::reach(budget, starts, next, |(b, held)| {
        at_start[b] = at_start[b].with(held);
        Visit::<()>::Expand
    });
    walked.map(|_| FlowHolds { at_start, at_raise })
}

/// [`crate::KeptFacts::returns_holding_cached`] and [`crate::KeptFacts::raises_holding_cached`]
/// of a method from its cache flow: for each name (`*`: every name, only
/// [`ReturnsHolding::kept`], [`ReturnsHolding::open`] and [`ReturnsHolding::may_remain`]), what the entry may hold at a normal
/// return, from what it holds where each block starts ([`at_block_starts`]) carried to the
/// block's return, and where an exception leaves the method. The value held when the method was
/// called stays along a path that passes no removal under the name and no
/// `self.__dict__.clear()`, and only calls that may return with it kept (`call_leaves`, `None`:
/// with every entry kept), as `MUT101` and `MUT111` read the same steps
/// ([`FlowSteps::of_block`]). Each name the method removes itself (and each it may remove from
/// another object) and each of `also` (those it removes through its calls) is decided on its
/// own, and so are the names it reads when it clears its namespace, itself or through a call
/// (`every`): `*` only stands for the others. A walk that runs out of budget establishes no
/// removal: the names it walks are open, as after a `self` call heki cannot tell about.
pub(crate) fn returns_keeping<'a>(
    flow: &'a CacheFlow,
    budget: &Budget,
    also: impl IntoIterator<Item = &'a str>,
    every: bool,
    call_leaves: impl Fn(Span, Option<&str>) -> CallLeaves,
) -> BTreeMap<String, Holding> {
    let steps = FlowSteps::of(flow);
    let mut names: BTreeSet<u32> = BTreeSet::new();
    let mut read: FxHashSet<u32> = FxHashSet::default();
    let mut clears = false;
    for block in &flow.blocks {
        for &(_, event) in &block.events {
            match event {
                CacheEvent::DeleteAttr(n)
                | CacheEvent::RemoveEntry(n)
                | CacheEvent::MayRemove(n) => {
                    names.insert(n);
                }
                CacheEvent::ClearDict => clears = true,
                CacheEvent::LoadAttr(n, _) => {
                    read.insert(n);
                }
                _ => {}
            }
        }
        names.extend(&block.removed_on_entry);
    }
    if every || clears {
        names.extend(&read);
    }
    // The names of `also` the flow does not name are numbered after the flow's own.
    let index: FxHashMap<&str, u32> = (flow.names.iter().enumerate())
        .map(|(i, n)| (n.as_str(), u32::try_from(i).unwrap_or(u32::MAX)))
        .collect();
    let mut extra: Vec<&str> = Vec::new();
    for name in also {
        names.insert(index.get(name).copied().unwrap_or_else(|| {
            extra.push(name);
            u32::try_from(flow.names.len() + extra.len() - 1).unwrap_or(u32::MAX)
        }));
    }
    let name_of = |n: u32| match flow.names.get(n as usize) {
        Some(name) => name.as_str(),
        None => extra[n as usize - flow.names.len()],
    };
    let mut out: BTreeMap<String, Holding> = BTreeMap::new();
    for name in names.into_iter().map(Some).chain([None]) {
        // What the `self` calls at a span leave, once per span.
        let leaves: RefCell<FxHashMap<Span, CallLeaves>> = RefCell::default();
        let leaves_at = |span: Span| {
            *(leaves.borrow_mut().entry(span))
                .or_insert_with(|| call_leaves(span, name.map(name_of)))
        };
        // Every name at once is only followed while each entry may be kept.
        let followed = |out: Holds| match name {
            Some(_) => out,
            None => out.of_every_entry(),
        };
        let after = |at: Holds, step: EntryStep| followed(at.after(step, leaves_at));
        let raised = |at: Holds, step: EntryStep| followed(at.raised(step, leaves_at));
        let held = match at_block_starts(flow, &steps, name, budget, after, raised) {
            Answer::Known(holds) => {
                let mut at_return = Holds::default();
                for (b, block) in flow.blocks.iter().enumerate() {
                    if block.returns && holds.at_start[b] != Holds::default() {
                        let end = (steps.of_block(b, name))
                            .fold(holds.at_start[b], |at, (_, step)| after(at, step));
                        at_return = at_return.join(end);
                    }
                }
                Holding {
                    returns: ReturnsHolding::of(at_return),
                    raises: ReturnsHolding::of(holds.at_raise),
                }
            }
            // An undecided walk establishes no removal, nor any value at a return or a raise.
            Answer::Open => {
                let open = ReturnsHolding {
                    open: true,
                    ..ReturnsHolding::default()
                };
                Holding {
                    returns: open,
                    raises: open,
                }
            }
        };
        if held != Holding::default() {
            out.insert(name.map_or("*", name_of).to_owned(), held);
        }
    }
    out
}

/// What the entry under one name may hold where a method returns normally and where an exception
/// leaves it ([`returns_keeping`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Holding {
    pub returns: ReturnsHolding,
    pub raises: ReturnsHolding,
}

impl ReturnsHolding {
    /// The ways `holds` names.
    fn of(holds: Holds) -> Self {
        Self {
            kept: holds.has(Hold::Kept),
            computed: holds.has(Hold::Computed),
            changed: holds.has(Hold::Changed),
            stored: holds.has(Hold::Stored),
            open: holds.has(Hold::Open),
            may_remain: holds.has(Hold::MayRemain),
        }
    }
}

/// The variables of `f` that are its `self` (its first parameter, through copies).
fn self_vars(f: &IrFunction) -> FxHashSet<VarId> {
    f.params
        .first()
        .map(|p| self_aliases(f, p.var))
        .unwrap_or_default()
}

/// Writes of `self.<attr>` in `f`'s own body with their attribute, in source order (none
/// without a `self` parameter): rebinding or deleting it, and changing the container it holds
/// in place (also through local copies of `self.<attr>`). `self.__dict__` itself is no
/// attribute a property reads.
pub fn self_attr_writes<'f>(shape: &FnShape<'f>) -> Vec<(&'f str, SelfAttrWrite)> {
    attr_writes(shape, &self_objects(shape.f))
}

/// The variables of `f` that are its `self`, as the one object [`attr_writes`] reads.
fn self_objects(f: &IrFunction) -> FxHashMap<VarId, u32> {
    self_vars(f).into_iter().map(|v| (v, 0)).collect()
}

/// An attribute of one of the objects [`attr_writes`] reads: the object's number and the name.
pub type Held<'f> = (u32, &'f str);

/// [`self_attr_writes`] of several objects at once (`self`, parameters, shared values): the
/// writes of `<obj>.<attr>` in `f`'s own body, where `objects` gives each variable holding one
/// of them the object's number. Each object is read on its own: a test of one object's attribute
/// says nothing of another's.
pub fn attr_writes<'f>(
    shape: &FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
) -> Vec<(&'f str, SelfAttrWrite)> {
    container_writes(shape, objects, &[])
}

/// [`attr_writes`], and the changes of the containers `containers` holds itself, each as the
/// attribute it is given (a parameter's default container).
pub fn container_writes<'f>(
    shape: &FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
    containers: &[(VarId, Held<'f>)],
) -> Vec<(&'f str, SelfAttrWrite)> {
    attr_write_ops(shape, objects, containers)
        .into_iter()
        .map(|((_, attr), w, _, _)| (attr, w))
        .collect()
}

/// A write that changes the value of `<obj>.<attr>` in place: the variable holding the value,
/// the method that changes it (`__setitem__` for an item store, `__delitem__` for an item
/// delete), and whether the method is called by its name.
type InPlaceOp<'f> = (VarId, &'f str, bool);

/// One write [`attr_write_ops`] finds: the attribute written, the write, the [`InPlaceOp`] of a
/// write that does not rebind the attribute, and the literal key of an item store or delete
/// ([`KeptWrite::key`]).
type WriteOp<'f> = (
    Held<'f>,
    SelfAttrWrite,
    Option<InPlaceOp<'f>>,
    Option<String>,
);

/// The variables holding `<obj>.<attr>` for the objects `objects` holds, and the containers
/// `containers` holds itself, through copies (their copy roots, [`FnShape::copy_root`]).
struct Holders<'s, 'f> {
    shape: &'s FnShape<'f>,
    roots: FxHashMap<VarId, Held<'f>>,
}

impl<'f> Holders<'_, 'f> {
    fn get(&self, v: &VarId) -> Option<&Held<'f>> {
        self.roots.get(&self.shape.copy_root(*v))
    }
}

fn holders<'s, 'f>(
    shape: &'s FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
    containers: &[(VarId, Held<'f>)],
) -> Holders<'s, 'f> {
    let mut roots: FxHashMap<VarId, Held<'f>> = containers.iter().copied().collect();
    for inst in shape.f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::AttrLoad { dst, obj, attr } = &inst.kind
            && let Some(&o) = objects.get(obj)
            && attr != "__dict__"
        {
            roots.insert(*dst, (o, attr));
        }
    }
    Holders { shape, roots }
}

/// [`attr_writes`], each as a [`WriteOp`].
fn attr_write_ops<'f>(
    shape: &FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
    containers: &[(VarId, Held<'f>)],
) -> Vec<WriteOp<'f>> {
    write_ops(shape, objects, &holders(shape, objects, containers))
}

pub(crate) fn setdefault_key<'f>(
    shape: &FnShape<'f>,
    method: &str,
    args: &[VarId],
    listed: bool,
) -> Option<&'f str> {
    args.first()
        .filter(|_| listed && method == "setdefault")
        .and_then(|k| shape.str_const(*k))
}

/// [`attr_write_ops`] with the holders ([`holders`]) found.
fn write_ops<'f>(
    shape: &FnShape<'f>,
    objects: &FxHashMap<VarId, u32>,
    alias: &Holders<'_, 'f>,
) -> Vec<WriteOp<'f>> {
    let f = shape.f;
    let mut defs: FxHashMap<VarId, &InstKind> = FxHashMap::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(d) = inst.kind.dst() {
            defs.insert(d, &inst.kind);
        }
    }
    // The branches finding a key of `<obj>.<attr>` missing, by the block they lead into, with
    // the key tested and whether the test was `get`: `if k not in <obj>.<attr>:`, the `else` of
    // `if k in <obj>.<attr>:`, and a `None` or falsy test of `<obj>.<attr>.get(k)`.
    let mut membership: FxHashMap<BlockId, Vec<(Held<'_>, VarId, bool)>> = FxHashMap::default();
    for p in &f.blocks {
        if let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &p.terminator
            && let Some(InstKind::Compare { op, lhs, rhs, .. }) = defs.get(cond)
            && matches!(op, CompareOpKind::In | CompareOpKind::NotIn)
            && let Some(&held) = alias.get(rhs)
        {
            let missing = if *op == CompareOpKind::NotIn {
                *then_bb
            } else {
                *else_bb
            };
            membership
                .entry(missing)
                .or_default()
                .push((held, *lhs, false));
        }
    }
    let def = |v: &VarId| defs.get(v).copied();
    let looked_up = |v: &VarId| match def(&shape.copy_root(*v))? {
        InstKind::MethodCall {
            recv, method, args, ..
        } if method == "get" && args.len() == 1 => Some((*alias.get(recv)?, args[0])),
        _ => None,
    };
    // A store another test also leads to (`or force`) may replace an item already there.
    let alone = guards::unset_branches(shape, &def, looked_up).into_iter();
    for t in alone.filter(guards::StateTest::alone) {
        let (held, key) = t.subject;
        membership
            .entry(t.init)
            .or_default()
            .push((held, key, true));
    }
    let budget = Budget::of_function("cache_flow::same_key", f);
    // Whether a test finds the key `index` stores under missing: `Some(true)` when only `get`
    // tests do.
    let guarded = |bb: BlockId, held: (u32, &str), index: &VarId| {
        let tests = membership.get(&bb)?;
        let found = |(h, k, _): &&(Held<'_>, VarId, bool)| {
            *h == held && same_key(shape, &budget, *k, *index)
        };
        let mut by = tests.iter().filter(found).map(|(_, _, by_get)| *by_get);
        let first = by.next()?;
        Some(first && by.all(|g| g))
    };
    // A store whose key is an element of a fresh list or set the function filled only with
    // keys an absence test of the same `<obj>.<attr>` found missing:
    // `wanted = [p for p in paths if p not in self._blobs]`, then `for p in wanted:
    // self._blobs[p] = ...`.
    let fresh = std::cell::OnceCell::new();
    // The keys the fresh list or set the store's key `index` iterates was filled with, each
    // with the block adding it.
    let filled = |index: &VarId| {
        let iterated = match def(&shape.copy_root(*index)) {
            Some(InstKind::IterNext { iter, .. }) => def(&shape.copy_root(*iter)),
            _ => None,
        };
        let Some(InstKind::MakeIter { iterable, .. }) = iterated else {
            return None;
        };
        let fresh = fresh.get_or_init(|| fresh_collections(shape));
        let adds: &Vec<(BlockId, VarId)> = fresh.get(&shape.copy_root(*iterable))?.as_ref()?;
        Some(adds)
    };
    let filtered = |held: (u32, &str), index: &VarId| {
        (filled(index)?.iter()).try_fold(false, |by_get, (bb, e)| {
            Some(by_get | guarded(*bb, held, e)?)
        })
    };
    // `(block, index, span, (object, attr), missing, in_place, key)` of each write, where
    // `missing` is `Some(missing_by_get)` for a memo-shaped one (no `in_place` op: it rebinds or
    // deletes the attribute).
    let mut found = Vec::new();
    // The objects the calls of the function are handed (`self.load()`, `helper(self)`), at the
    // calls, and the writes in `found` whose `get` test only the filter of their keys overrides,
    // with the blocks the filter adds a key in.
    let mut handed: Vec<((BlockId, usize), u32)> = Vec::new();
    let mut by_filter: Vec<(usize, Vec<BlockId>)> = Vec::new();
    for bb in &f.blocks {
        for (index, inst) in bb.insts.iter().enumerate() {
            if matches!(
                inst.kind,
                InstKind::Call { .. } | InstKind::MethodCall { .. }
            ) {
                let operands = inst.kind.operands().into_iter();
                let objects = operands.filter_map(|v| objects.get(&shape.copy_root(v)));
                handed.extend(objects.map(|&o| ((bb.id, index), o)));
            }
            let rebound = match &inst.kind {
                InstKind::AttrDelete { obj, attr } => Some((*obj, attr.as_str())),
                kind => guards::stored_attr(shape, kind).map(|(obj, attr, _)| (obj, attr)),
            }
            .filter(|(_, attr)| *attr != "__dict__");
            let w = match &inst.kind {
                _ if rebound.is_some() => rebound.and_then(|(obj, attr)| {
                    objects.get(&obj).map(|&o| ((o, attr), None, None, None))
                }),
                InstKind::SubscriptStore {
                    obj,
                    index,
                    key_const,
                    ..
                } => alias.get(obj).map(|&held| {
                    let op = (*obj, "__setitem__", false);
                    // A `get` test alone may miss a key holding a falsy item: the membership
                    // test that filtered the keys proves more.
                    let missing = match guarded(bb.id, held, index) {
                        Some(true) => {
                            let filter = filtered(held, index);
                            if filter == Some(false)
                                && let Some(adds) = filled(index)
                            {
                                by_filter.push((found.len(), adds.iter().map(|a| a.0).collect()));
                            }
                            Some(filter.unwrap_or(true))
                        }
                        found => found.or_else(|| filtered(held, index)),
                    };
                    (held, missing, Some(op), key_const.clone())
                }),
                InstKind::SubscriptDelete { obj, key_const, .. } => alias.get(obj).map(|&held| {
                    let op = (*obj, "__delitem__", false);
                    (held, None, Some(op), key_const.clone())
                }),
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    star_from,
                    ..
                } if container_mutator(method) => alias.get(recv).map(|&held| {
                    let op = (*recv, method.as_str(), true);
                    let key = setdefault_key(shape, method, args, star_from.is_none());
                    (
                        held,
                        (method == "setdefault").then_some(false),
                        Some(op),
                        key.map(str::to_owned),
                    )
                }),
                _ => None,
            };
            if let Some((held, missing, in_place, key)) = w {
                found.push((bb.id, index, inst.span, held, missing, in_place, key));
            }
        }
    }
    if found.is_empty() {
        return Vec::new();
    }
    // The filter found the key missing before the loop, the `get` test at the store. A call
    // handed the object, or another write of the same dict, that runs after the filter and
    // before the store may put a falsy item under the key: then the `get` test decides. One
    // before the filter (`setdefault("head", 0)`, then the filter) the filter has seen. Each is
    // one walk over the blocks: past [`guarded::ORDERED_EVENTS`] of them, every one counts.
    for (i, adds) in by_filter {
        let (store, held) = ((found[i].0, found[i].1), found[i].3);
        let others = (handed.iter())
            .filter(|(_, o)| *o == held.0)
            .map(|(at, _)| *at)
            .chain(
                (found.iter().enumerate())
                    .filter(|(j, w)| *j != i && w.3 == held)
                    .map(|(_, w)| (w.0, w.1)),
            )
            .collect::<Vec<_>>();
        let after_filter =
            AfterStarts::of(shape, &adds.iter().map(|&b| (b, 0)).collect::<Vec<_>>());
        let between = |&(b, at): &(BlockId, usize)| {
            after_filter.after(b, at) && AfterStarts::of(shape, &[(b, at)]).after(store.0, store.1)
        };
        if others.len() > guarded::ORDERED_EVENTS || others.iter().any(between) {
            found[i].4 = Some(true);
        }
    }
    let mut written: FxHashMap<&str, FxHashSet<u32>> = FxHashMap::default();
    for (_, _, _, (o, attr), _, _, _) in &found {
        written.entry(attr).or_default().insert(*o);
    }
    let lazy = lazy_init_blocks(shape, &def, objects, &written);
    let mut out: Vec<WriteOp<'f>> = found
        .into_iter()
        .map(|(block, index, span, held, missing, in_place, key)| {
            let inside = |r: &&LazyInitBlocks<'_>| r.blocks[block.0 as usize];
            let write = SelfAttrWrite {
                attr: 0,
                span,
                block,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                memo_shaped: missing.is_some(),
                missing_by_get: missing == Some(true),
                rebinds: in_place.is_none(),
                lazy_init: lazy.iter().filter(inside).any(|r| r.held == held),
                in_lazy_init: (lazy.iter().filter(inside))
                    .any(|r| r.initializes && r.held.0 == held.0),
                kept: None,
            };
            (held, write, in_place, key)
        })
        .collect();
    out.sort_by_key(|(_, w, _, _)| w.span);
    out
}

/// The lists and sets `f` creates empty (`[]`, `set()` as a display, an inlined comprehension's
/// accumulator), by value, each with the elements it adds to them (`append` / `add` of one
/// value, by block): `None` for one that other code reads, changes, or receives (any use
/// other than a copy, an `append` / `add`, or an iteration). One pass over the function.
fn fresh_collections(shape: &FnShape<'_>) -> FxHashMap<VarId, Option<Vec<(BlockId, VarId)>>> {
    let f = shape.f;
    let root = |v: VarId| shape.copy_root(v);
    let mut out: FxHashMap<VarId, Option<Vec<(BlockId, VarId)>>> = FxHashMap::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let InstKind::AllocBuiltin {
            dst,
            kind: BuiltinKind::List | BuiltinKind::Set,
            elems,
        } = &inst.kind
            && elems.is_empty()
        {
            out.insert(*dst, Some(Vec::new()));
        }
    }
    if out.is_empty() {
        return out;
    }
    let escape = |out: &mut FxHashMap<VarId, Option<Vec<(BlockId, VarId)>>>, v: VarId| {
        if let Some(entry) = out.get_mut(&root(v)) {
            *entry = None;
        }
    };
    for bb in &f.blocks {
        for phi in &bb.phis {
            for (_, v) in &phi.incoming {
                escape(&mut out, *v);
            }
        }
        for inst in &bb.insts {
            match &inst.kind {
                InstKind::Copy { .. } | InstKind::MakeIter { .. } => {}
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    kwargs,
                    star_from: None,
                    ..
                } if matches!(method.as_str(), "append" | "add")
                    && args.len() == 1
                    && kwargs.is_empty()
                    && out.contains_key(&root(*recv)) =>
                {
                    escape(&mut out, args[0]);
                    if let Some(Some(adds)) = out.get_mut(&root(*recv)) {
                        adds.push((bb.id, args[0]));
                    }
                }
                kind => {
                    for v in kind.operands() {
                        escape(&mut out, v);
                    }
                }
            }
        }
        if let Terminator::Branch { cond: v, .. }
        | Terminator::Return(Some(v))
        | Terminator::Raise(Some(v)) = bb.terminator
        {
            escape(&mut out, v);
        }
    }
    out
}

/// Whether the keys `tested` and `stored` are the same: one value, equal constants, or the same
/// expression of the same values (`id(raw)` or `name.lower()` evaluated twice, `(a, b)` built
/// twice, `obj.name` read twice). Each pair of values is compared once; past `budget` the keys
/// are not the same.
fn same_key(shape: &FnShape<'_>, budget: &Budget, tested: VarId, stored: VarId) -> bool {
    let root = |v: VarId| shape.copy_root(v);
    let found = walk::reach(
        budget,
        [(root(tested), root(stored))],
        |(a, b), next| {
            let operands = |v: VarId| shape.inst(v).map(|i| i.kind.operands()).unwrap_or_default();
            let pairs = operands(a).into_iter().zip(operands(b));
            next.extend(pairs.map(|(a, b)| (root(a), root(b))));
        },
        |(a, b)| {
            if a == b {
                return Visit::Prune;
            }
            match (shape.inst(a), shape.inst(b)) {
                (Some(x), Some(y)) if same_head(&x.kind, &y.kind) => Visit::Expand,
                _ => Visit::Stop(()),
            }
        },
    );
    found == Answer::Known(None)
}

/// Whether two instructions compute the same from operands taken in the same order: equal
/// constants, the same global, the same attribute, a call of the same arity without keywords, a
/// method of the same name, or a tuple of the same length.
fn same_head(x: &InstKind, y: &InstKind) -> bool {
    let plain =
        |kwargs: &[(Option<String>, VarId)], star: &Option<u8>| kwargs.is_empty() && star.is_none();
    match (x, y) {
        (InstKind::Const { literal: l, .. }, InstKind::Const { literal: r, .. }) => {
            l == r && !matches!(l, ConstLiteral::Other | ConstLiteral::Bytes)
        }
        (InstKind::LoadGlobal { name: l, .. }, InstKind::LoadGlobal { name: r, .. }) => l == r,
        (InstKind::AttrLoad { attr: l, .. }, InstKind::AttrLoad { attr: r, .. }) => l == r,
        (
            InstKind::Call {
                callee_var: Some(_),
                args: a1,
                kwargs: k1,
                star_from: s1,
                ..
            },
            InstKind::Call {
                callee_var: Some(_),
                args: a2,
                kwargs: k2,
                star_from: s2,
                ..
            },
        ) => a1.len() == a2.len() && plain(k1, s1) && plain(k2, s2),
        (
            InstKind::MethodCall {
                method: m1,
                args: a1,
                kwargs: k1,
                star_from: s1,
                ..
            },
            InstKind::MethodCall {
                method: m2,
                args: a2,
                kwargs: k2,
                star_from: s2,
                ..
            },
        ) => m1 == m2 && a1.len() == a2.len() && plain(k1, s1) && plain(k2, s2),
        (
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems: e1,
                ..
            },
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems: e2,
                ..
            },
        ) => e1.len() == e2.len(),
        _ => false,
    }
}

/// One branch [`lazy_init_blocks`] finds: the attribute it tests, the blocks (by id) only its
/// "unset" outcome leads to, and whether every way out of it sets the attribute.
struct LazyInitBlocks<'f> {
    held: Held<'f>,
    blocks: Vec<bool>,
    initializes: bool,
}

/// The attributes of the objects `objects` holds that `f` initializes lazily, among the
/// `written` ones, each with the blocks (by id) that only the "unset" outcome of one of its
/// `None` / falsy tests leads to ([`guards::lazy_init_branches`], [`guards::dominated`]): every
/// path from the entry to such a block runs through the branch (normal and exception edges).
/// The walks, and those finding whether every way out of the branch sets the attribute
/// ([`guards::initializes`]), share the function's budget ([`guards::Cells`]). Past it, none is
/// kept.
fn lazy_init_blocks<'f>(
    shape: &FnShape<'_>,
    def: guards::DefOf<'_, '_>,
    objects: &FxHashMap<VarId, u32>,
    written: &FxHashMap<&'f str, FxHashSet<u32>>,
) -> Vec<LazyInitBlocks<'f>> {
    let mut cells = guards::Cells::of(shape.f);
    let mut values = FxHashMap::default();
    let mut found = Vec::new();
    let branches = guards::lazy_init_branches(shape)
        .into_iter()
        .filter_map(|b| {
            let o = *objects.get(&b.obj)?;
            let (attr, by) = written.get_key_value(b.attr.as_str())?;
            by.contains(&o).then_some(((o, *attr), b))
        });
    for (held, b) in branches {
        found.push(LazyInitBlocks {
            held,
            blocks: guards::dominated(shape, b.init, &mut cells),
            initializes: guards::initializes(shape, def, &mut values, &b, &mut cells),
        });
        if cells.spent() {
            return Vec::new();
        }
    }
    found
}

/// The entries of `self.__dict__` that loops over string constants remove, one item per
/// iteration (`for name in ("a", "b"): self.__dict__.pop(name, None)`).
struct LoopRemovals<'a, 's> {
    shape: &'a FnShape<'s>,
    tcx: &'a TypeCtx<'a>,
    types: &'a FxHashMap<VarId, Val>,
    own: &'a OwnInstance<'a>,
    /// The spans of the calls with a `self` receiver.
    self_calls: &'a FxHashSet<Span>,
    /// Count the scan once per instruction examined across the function's loops.
    body_steps: std::cell::OnceCell<Budget>,
}

/// What a loop's body may do to the entries it removes ([`LoopRemovals::body_effect`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyEffect {
    /// Neither of the others: each entry stays removed.
    Clears,
    /// Store a value back under one of the names: the entry may hold a value no getter
    /// computed.
    StoresBack,
    /// Compute one again: read it, or call a method on `self`, which may read it.
    Computes,
}

/// The names a store in `self.__dict__` may put a value under ([`OwnInstance::entry_store`]).
enum EntryStore {
    /// One of these.
    Named(Vec<String>),
    /// Names heki cannot list.
    Any,
}

impl OwnInstance<'_> {
    /// The names the instruction `kind` may store a value under in the instance's `__dict__`
    /// through the namespace ([`stores::namespace_op`]): an item store or `setdefault` under a
    /// key, and `update` with keywords, a `**` mapping, or a mapping, whose keys
    /// [`stores::update_keys`] lists. A key heki cannot read stores any name. So does an
    /// attribute store on the instance under a name heki cannot read (`setattr(self, name, v)`,
    /// `self.__dict__ = state`, [`stores::attr_op`]), and one under the names of a loop's display
    /// stores each of them. A store under one name is a write of the attribute
    /// ([`CacheFlow::writes`]).
    fn entry_store(
        &self,
        tcx: &TypeCtx<'_>,
        shape: &FnShape<'_>,
        kind: &InstKind,
    ) -> Option<EntryStore> {
        let (f, types) = (shape.f, self.types);
        let def = |v: VarId| shape.inst(v);
        let key = |k: VarId| stores::key_name(tcx, f, k, &def, types);
        if let Some(stores::AttrOp::Store { obj, name, .. }) =
            stores::attr_op(kind, |v| types.get(&v), key)
            && self.self_vars.contains(&obj)
        {
            return match name {
                stores::AttrName::Named(_) => None,
                stores::AttrName::OneOf(names) => Some(EntryStore::Named(names)),
                _ => Some(EntryStore::Any),
            };
        }
        let listed = |name: stores::AttrName<'_>| match name {
            stores::AttrName::Named(n) => EntryStore::Named(vec![n.into_owned()]),
            stores::AttrName::OneOf(names) => EntryStore::Named(names),
            _ => EntryStore::Any,
        };
        let mapping = |m: VarId| listed(stores::update_keys(tcx, f, m, &def, types));
        // `update(*args)` unpacks its argument into the mappings or pairs it stores.
        let starred = matches!(
            kind,
            InstKind::MethodCall {
                star_from: Some(_),
                ..
            }
        );
        match stores::namespace_op(kind, &self.dicts, key) {
            stores::NamespaceOp::Stores { name, .. } => Some(listed(name)),
            stores::NamespaceOp::Updates(kwargs) => {
                let each = kwargs.iter().map(|(keyword, value)| match keyword {
                    Some(k) => EntryStore::Named(vec![k.clone()]),
                    None => mapping(*value),
                });
                Some(each.fold(EntryStore::Named(Vec::new()), EntryStore::join))
            }
            stores::NamespaceOp::StoresAny { value } => {
                Some(value.filter(|_| !starred).map_or(EntryStore::Any, mapping))
            }
            _ => None,
        }
    }
}

impl EntryStore {
    /// The names either of two stores may put a value under.
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Named(mut names), Self::Named(more)) => {
                names.extend(more);
                Self::Named(names)
            }
            _ => Self::Any,
        }
    }
}

impl LoopRemovals<'_, '_> {
    /// The names each block starts with removed ([`FlowBlock::removed_on_entry`]), each with
    /// whether the loop may have stored a value back under it ([`FlowBlock::stored_on_entry`]).
    /// A loop that runs out of items has run every iteration, so when every iteration that
    /// completes removes the entry of its item (the key is the loop's target, with `pop`,
    /// `__delitem__`, or `del` on every path from the header back to it), the block only that
    /// end reaches starts with every item removed. A read of one in the body, or a call on
    /// `self` there, which may read it, may compute it again before a write later in the body
    /// ([`BodyEffect::Computes`]). `key_name` is the constant key of a removal, which names one
    /// entry itself.
    fn by_exit(
        &self,
        key_name: &dyn Fn(VarId) -> Option<String>,
    ) -> FxHashMap<BlockId, (Vec<String>, bool)> {
        let f = self.shape.f;
        let mut removals: Vec<((BlockId, usize), VarId)> = Vec::new();
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let key = match &inst.kind {
                    InstKind::SubscriptDelete { obj, index, .. }
                        if self.own.dicts.contains(obj) =>
                    {
                        Some(*index)
                    }
                    InstKind::MethodCall {
                        recv, method, args, ..
                    } if self.own.dicts.contains(recv)
                        && matches!(method.as_str(), "pop" | "__delitem__") =>
                    {
                        args.first().copied()
                    }
                    _ => None,
                };
                if let Some(key) = key.filter(|k| key_name(*k).is_none()) {
                    removals.push(((bb.id, i), key));
                }
            }
        }
        let mut out: FxHashMap<BlockId, (Vec<String>, bool)> = FxHashMap::default();
        if removals.is_empty() {
            return out;
        }
        let owner = "heki_effect::cache_flow::LoopRemovals::by_exit";
        // What a loop over constant names decides once, kept by its item variable: removals
        // of the same loop share the scan of its body, and once one removal is found on every
        // iteration the others add nothing.
        let mut loops: FxHashMap<VarId, Option<RemovalLoop>> = FxHashMap::default();
        let mut proved: FxHashSet<VarId> = FxHashSet::default();
        let def = |v: VarId| self.shape.inst(v);
        crate::paths::with_paths(self.tcx, f, self.types, owner, |paths, _| {
            for (at, key) in removals {
                let Some((item, names)) =
                    stores::loop_constant_names(self.tcx, f, key, &def, self.types)
                else {
                    continue;
                };
                if proved.contains(&item) {
                    continue;
                }
                let found = (loops.entry(item)).or_insert_with(|| self.removal_loop(item, &names));
                if let Some(lp) = found
                    && self.shape.in_loop(lp.index, at.0)
                    && paths.on_every_iteration(lp.index, at, Progress::Called)
                        == Answer::Known(Must::Every)
                {
                    proved.insert(item);
                    let (removed, stored) = out.entry(lp.exit).or_default();
                    removed.extend(names);
                    *stored |= lp.stores_back;
                }
            }
        });
        out
    }

    /// The loop whose header takes `item` from its iterator, when the block only its end
    /// reaches is one the loop alone leads to and its body may not compute one of `names`
    /// again ([`Self::body_effect`]).
    fn removal_loop(&self, item: VarId, names: &[String]) -> Option<RemovalLoop> {
        let f = self.shape.f;
        let (index, lp, exit) = f.loops.iter().enumerate().find_map(|(li, lp)| {
            let header = f.block(lp.header);
            match (header.insts.first().map(|i| &i.kind), &header.terminator) {
                (
                    Some(InstKind::IterNext { dst, .. }),
                    Terminator::Branch { cond, else_bb, .. },
                ) if *dst == item && *cond == item => Some((li, lp, *else_bb)),
                _ => None,
            }
        })?;
        if self.shape.preds(exit) != [lp.header] {
            return None;
        }
        let effect = self.body_effect(lp, names);
        (effect != BodyEffect::Computes).then_some(RemovalLoop {
            index,
            exit,
            stores_back: effect == BodyEffect::StoresBack,
        })
    }

    /// What the body of `lp` may do to `names` after it removed them. It computes one again
    /// when it reads one on `self` or calls a method on `self`. It stores one back when it
    /// stores one on `self` (`self.name = v`, `setattr(self, attr, v)`) or puts an item into
    /// `self.__dict__` under one of them or under a key heki cannot name
    /// ([`OwnInstance::entry_store`]).
    fn body_effect(&self, lp: &heki_ir::NaturalLoop, names: &[String]) -> BodyEffect {
        let f = self.shape.f;
        let on_self = |obj: &VarId| self.own.self_vars.contains(obj);
        let named = |name: Option<&str>| name.is_none_or(|n| names.iter().any(|m| m == n));
        let steps = self
            .body_steps
            .get_or_init(|| Budget::unmetered("cache_flow::LoopRemovals::body_effect"));
        let mut effect = BodyEffect::Clears;
        for inst in lp.body.iter().flat_map(|b| &f.block(*b).insts) {
            steps.take(1);
            if self.computes_again(inst, names) {
                return BodyEffect::Computes;
            }
            let stores = match &inst.kind {
                InstKind::AttrStore { obj, attr, .. } => on_self(obj) && names.contains(attr),
                // `setattr(self, attr, v)` with the loop's item, or with one of the names.
                InstKind::Call { callee, args, .. } if callee == "setattr" && args.len() == 3 => {
                    on_self(&args[0]) && named(self.shape.str_const(args[1]))
                }
                kind => match self.own.entry_store(self.tcx, self.shape, kind) {
                    Some(EntryStore::Named(keys)) => keys.iter().any(|k| named(Some(k))),
                    Some(EntryStore::Any) => true,
                    None => false,
                },
            };
            if stores {
                effect = BodyEffect::StoresBack;
            }
        }
        effect
    }

    /// Whether `inst` may compute one of `names` again: it reads one on `self`
    /// ([`OwnInstance::read_of`], also as an argument of a store under another key:
    /// `update(stamp=getattr(self, attr))`), or calls a method on `self`.
    fn computes_again(&self, inst: &heki_ir::Inst, names: &[String]) -> bool {
        self.self_calls.contains(&inst.span)
            || (self.own.read_of(self.shape, &inst.kind))
                .is_some_and(|name| name.is_none_or(|n| names.iter().any(|m| m == n)))
    }
}

/// A loop over constant names whose removals may take the entry of each of them out
/// ([`LoopRemovals::removal_loop`]): its place in `IrFunction::loops`, the block only its
/// end reaches, and whether its body may store a value back under one of the names.
struct RemovalLoop {
    index: usize,
    exit: BlockId,
    stores_back: bool,
}

/// Keeps of the exception points of each block ([`FlowBlock::raises`]) the first of each run
/// with no event or write between them.
fn first_raise_of_each_run(blocks: &mut [FlowBlock], writes: &[SelfAttrWrite]) {
    if blocks.iter().all(|b| b.raises.len() < 2) {
        return;
    }
    let mut marks: Vec<Vec<u32>> = (blocks.iter())
        .map(|b| b.events.iter().map(|(i, _)| *i).collect())
        .collect();
    for w in writes {
        if let Some(block) = marks.get_mut(w.block.0 as usize) {
            block.push(w.index);
        }
    }
    for (block, marks) in blocks.iter_mut().zip(&mut marks) {
        marks.sort_unstable();
        // The entry holds at `r` what the points before `r` leave: a new value only when a
        // point lies between the last kept one and `r`. Both move forward only.
        let (mut last, mut mark): (Option<u32>, usize) = (None, 0);
        block.raises.retain(|&r| {
            let keep = last.is_none_or(|l| {
                while marks.get(mark).is_some_and(|&m| m < l) {
                    mark += 1;
                }
                marks.get(mark).is_some_and(|&m| m < r)
            });
            if keep {
                last = Some(r);
            }
            keep
        });
        block.raises.shrink_to_fit();
    }
}

/// The name a variable holding a key names: a string literal, a `Final` string constant, or a
/// parameter of the function itself ([`param_named`]).
fn key_names<'s>(
    shape: &'s FnShape<'_>,
    tcx: &'s TypeCtx<'_>,
    types: &'s FxHashMap<VarId, Val>,
) -> impl Fn(VarId) -> Option<String> + 's {
    move |v| {
        (shape.str_const(v).map(str::to_owned))
            .or_else(|| tcx.str_constant_in(shape, v, types))
            .or_else(|| param_named(shape.f, shape.copy_root(v)))
    }
}

/// [`crate::entry_named_by_param`] of the parameter `v` is, itself: the name a call passes for
/// it.
fn param_named(f: &IrFunction, v: VarId) -> Option<String> {
    let p = (f.params.iter()).position(|p| p.var == v && !p.is_vararg && !p.is_kwarg)?;
    u8::try_from(p).ok().map(crate::entry_named_by_param)
}

/// The blocks of `f` (whose variables have the inferred values of `own`) with the points that
/// invalidate or read a cached property of its own instance.
fn flow_blocks(
    shape: &FnShape<'_>,
    key: &FuncKey,
    sites: &[CallSite],
    tcx: &TypeCtx<'_>,
    kept: Option<&[KeptPoint]>,
    own: &OwnInstance<'_>,
    names: &mut Names,
) -> Vec<FlowBlock> {
    let (f, types) = (shape.f, own.types);
    let self_vars = &own.self_vars;
    let key_name = key_names(shape, tcx, types);
    let self_calls: FxHashSet<Span> = sites
        .iter()
        .filter(|s| s.recv_is_self && &s.caller == key)
        .map(|s| s.span)
        .collect();
    let project_calls: FxHashSet<Span> = sites
        .iter()
        .filter(|s| &s.caller == key && !s.project_callees().is_empty())
        .map(|s| s.span)
        .collect();
    let loop_removals = LoopRemovals {
        shape,
        tcx,
        types,
        own,
        body_steps: std::cell::OnceCell::new(),
        self_calls: &self_calls,
    }
    .by_exit(&key_name);
    let mut kept_at: FxHashMap<(BlockId, u32), Vec<&KeptRemovalKind>> = FxHashMap::default();
    for p in kept.into_iter().flatten() {
        kept_at.entry((p.block, p.index)).or_default().push(&p.kind);
    }
    let mut blocks = vec![FlowBlock::default(); f.blocks.len()];
    let kept_events = |bb: BlockId, at: u32, names: &mut Names, events: &mut Vec<_>| {
        for kind in kept_at.get(&(bb, at)).into_iter().flatten() {
            let event = match kind {
                KeptRemovalKind::Named(name) | KeptRemovalKind::Replaces(name) => {
                    CacheEvent::MayRemove(names.index(name))
                }
                KeptRemovalKind::Any | KeptRemovalKind::Suspends => CacheEvent::MayRemoveAny,
                KeptRemovalKind::Runs(span) => CacheEvent::Calls(*span),
            };
            events.push((at, event));
        }
    };
    for bb in &f.blocks {
        let mut events = Vec::new();
        let mut raises = Vec::new();
        // The variables holding the function a project call of the block runs: the module or an
        // enclosing scope binds it, and loading it does not raise.
        let callee_vars: FxHashSet<VarId> = (bb.insts.iter())
            .filter(|inst| project_calls.contains(&inst.span))
            .filter_map(|inst| match &inst.kind {
                InstKind::Call { callee_var, .. } => *callee_var,
                _ => None,
            })
            .collect();
        for (index, inst) in bb.insts.iter().enumerate() {
            let at = u32::try_from(index).unwrap_or(u32::MAX);
            kept_events(bb.id, at, names, &mut events);
            let raises_from = inst.kind.may_raise()
                && namespace_load(&inst.kind, |v| types.get(&v))
                    .is_none_or(|(_, obj)| !self_vars.contains(&obj))
                && !matches!(
                    &inst.kind,
                    InstKind::LoadGlobal { dst, .. } | InstKind::LoadDeref { dst, .. }
                        if callee_vars.contains(dst)
                );
            // `getattr(self, "data")` calls the getter as `self.data` does: a read, whose getter
            // run is a project call as the attribute load's is, not a `self` call of the getter.
            let read = own.read_of(shape, &inst.kind).flatten();
            let self_call = matches!(
                inst.kind,
                InstKind::MethodCall { .. } | InstKind::Call { .. }
            ) && read.is_none()
                && self_calls.contains(&inst.span);
            // `getattr(self, name)` with a parameter `name` reads the entry that parameter
            // names, as a removal under it removes it ([`param_named`]).
            let read = read
                .map(str::to_owned)
                .or_else(|| match own.read_target(&inst.kind) {
                    Some(Err(key)) => param_named(f, shape.copy_root(key)),
                    _ => None,
                });
            let project_call = kept.is_some() && !self_call && project_calls.contains(&inst.span);
            if project_call {
                events.push((at, CacheEvent::Calls(inst.span)));
            }
            let event = match own.removal(&inst.kind, &key_name) {
                Some(OwnRemoval::Attr(name)) => {
                    name.map(|n| CacheEvent::DeleteAttr(names.index(&n)))
                }
                Some(OwnRemoval::Entry(name)) => {
                    name.map(|n| CacheEvent::RemoveEntry(names.index(&n)))
                }
                Some(OwnRemoval::All) => Some(CacheEvent::ClearDict),
                None if self_call => Some(CacheEvent::SelfCall(inst.span)),
                None => {
                    (read.as_deref()).map(|name| CacheEvent::LoadAttr(names.index(name), inst.span))
                }
            };
            if raises_from {
                // A removal raises only when the entry is absent: it is gone after it either
                // way. A call may raise after doing part of what it does, or before: for a
                // `self` call, its method's facts of where it raises tell both, and for a project
                // call on another receiver, what the walk takes it to leave where it raises
                // ([`raised_call`]). One that unpacks its arguments may also raise binding them,
                // before its target runs.
                let removes = matches!(
                    event,
                    Some(
                        CacheEvent::DeleteAttr(_)
                            | CacheEvent::RemoveEntry(_)
                            | CacheEvent::ClearDict
                    )
                );
                let calls = matches!(
                    inst.kind,
                    InstKind::MethodCall { .. } | InstKind::Call { .. }
                );
                let unpacks = match &inst.kind {
                    InstKind::Call {
                        kwargs, star_from, ..
                    }
                    | InstKind::MethodCall {
                        kwargs, star_from, ..
                    } => star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none()),
                    _ => false,
                };
                // An attribute load of the instance raises where the getter it runs does,
                // before it stores anything: the entry holds there what it held before the load
                // (`self.default_path` opening a file). The point after it would also take the
                // value a read of the property computes as one the handler may find.
                if !removes && (unpacks || read.is_some() || !(self_call || project_call)) {
                    raises.push(at);
                }
                if removes || calls {
                    raises.push(at.saturating_add(1));
                }
            }
            if let Some(event) = event {
                events.push((at, event));
            } else if matches!(
                inst.kind,
                InstKind::SubscriptStore { .. }
                    | InstKind::MethodCall { .. }
                    | InstKind::Call { .. }
                    | InstKind::AttrStore { .. }
            ) {
                match own.entry_store(tcx, shape, &inst.kind) {
                    Some(EntryStore::Named(keys)) => events.extend(
                        (keys.iter()).map(|k| (at, CacheEvent::StoresEntry(names.index(k)))),
                    ),
                    Some(EntryStore::Any) => events.push((at, CacheEvent::StoresAnyEntry)),
                    None => {}
                }
            }
        }
        // The block's end (a branch's truth test, a `raise`) is a point past its instructions.
        let end = u32::try_from(bb.insts.len()).unwrap_or(u32::MAX);
        kept_events(bb.id, end, names, &mut events);
        if matches!(bb.terminator, Terminator::Raise(_)) {
            raises.push(end.saturating_add(1));
        }
        // The index keeps the flow for the whole run: no room for more events.
        events.shrink_to_fit();
        let instance_none = own.none_side(shape, bb);
        blocks[bb.id.0 as usize] = FlowBlock {
            succs: (bb.terminator.successors().into_iter())
                .filter(|succ| Some(*succ) != instance_none)
                .collect(),
            returns: matches!(bb.terminator, Terminator::Return(_)),
            exc_target: bb.exc_target,
            raises,
            events,
            removed_on_entry: (loop_removals.get(&bb.id).into_iter())
                .flat_map(|(removed, _)| removed)
                .map(|name| names.index(name))
                .collect(),
            stored_on_entry: (loop_removals.get(&bb.id).into_iter())
                .filter(|(_, stored)| *stored)
                .flat_map(|(removed, _)| removed)
                .map(|name| names.index(name))
                .collect(),
            lacks_along: (own.lacking_along(shape, bb, &key_name))
                .map(|(succ, name)| (succ, names.index(&name))),
        };
    }
    blocks
}
