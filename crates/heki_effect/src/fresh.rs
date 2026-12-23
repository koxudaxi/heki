//! `MUT119`'s facts: where a new builtin container comes from, and the functions every return of
//! which is one that nothing else holds.
//!
//! [`source`] names what makes the object an instruction defines: the builtin itself (a display,
//! a comprehension, a builtin constructor), a copy the catalog describes or a slice of a builtin
//! sequence, or a call of project functions (a property read calls its getter). A function's
//! [`FreshReturn`] says that every value it returns comes from one of them, with one container
//! kind, and that nothing the function does may keep it: walking back from the returned values
//! through copies and phis to where each is made, then forward from there over every use. An
//! object stored, captured, yielded, raised, handed to a call that may keep it, handed to a
//! method that may return something holding it (`d.values()`, unless the walk follows the view),
//! used as a key (the special method of the object it indexes receives it), or read through an
//! attribute (a bound method holds its object) may be held elsewhere. The calls' own facts come
//! from propagation, which resolves the functions a local fact names.

use crate::ownership::Live;
use crate::readonly::{ContainerKind, result_detached_from_container, returns_container_view};
use crate::{Callee, EffectSummary, FuncKey, Val};
use heki_ir::walk::{Budget, Def, FnShape, Use, Visit, reach};
use heki_ir::{BlockId, BuiltinKind, FunctionKind, InstKind, Terminator, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// What every value a function returns is ([`FreshReturns`]): a builtin container of one kind
/// that the call made and that nothing else holds when it returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreshReturn {
    /// `None` only in a local fact whose returned values all come from `calls`.
    pub kind: Option<ContainerKind>,
    /// Every returned container is built as the builtin class itself, and every call or property
    /// read returning one resolves to every implementation it can run. A copy's class comes from
    /// the copied value's inferred type, which under R2 may be a project subclass's.
    pub built: bool,
    /// The project functions whose results the function returns, each of which must return a
    /// new container of the same kind (local: propagation resolves them, and a final fact names
    /// none).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<FuncKey>,
}

impl FreshReturn {
    /// Add one source of a returned value; `false` when its kind differs from the others'.
    fn add(&mut self, source: Source<'_>) -> bool {
        let kind = match source {
            Source::Calls { keys, complete } => {
                self.built &= complete;
                self.calls.extend(keys.iter().cloned());
                return true;
            }
            Source::Built(kind) => kind,
            Source::Copied(kind) => {
                self.built = false;
                kind
            }
        };
        self.joins(kind)
    }

    /// Whether `kind` is the kind of the containers so far (setting it when there is none yet).
    pub fn joins(&mut self, kind: ContainerKind) -> bool {
        *self.kind.get_or_insert(kind) == kind
    }

    /// Join the final fact of a project function whose result is the container (`None` when it
    /// has none); `false` when there is none or its kind differs.
    pub fn join_callee(&mut self, callee: Option<&Self>) -> bool {
        let Some(callee) = callee else {
            return false;
        };
        self.built &= callee.built;
        callee.kind.is_some_and(|kind| self.joins(kind))
    }
}

/// The [`FreshReturn`] facts of a file's functions ([`crate::OptInTables::fresh_returns`]), kept
/// beside their summaries: only the functions that have one pay for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreshReturns {
    /// The local facts (IR-free).
    #[serde(default, skip_serializing_if = "FxHashMap::is_empty")]
    pub local: FxHashMap<FuncKey, FreshReturn>,
    /// The final facts: the local ones whose functions propagation found to return new
    /// containers of the same kind ([`crate::ProjectIndex::fresh_return`]).
    #[serde(default, skip_serializing_if = "FxHashMap::is_empty")]
    pub resolved: FxHashMap<FuncKey, FreshReturn>,
}

impl FreshReturns {
    /// Join the local fact of another definition of `func` (conditional definitions) into the
    /// first one's. A must-fact: it holds only when both return new containers, of one kind.
    pub(crate) fn join_definition(&mut self, func: &FuncKey, fact: Option<FreshReturn>) {
        let joined = match (self.local.remove(func), fact) {
            (Some(mut a), Some(b)) => b.kind.is_none_or(|k| a.joins(k)).then(|| {
                a.built &= b.built;
                a.calls.extend(b.calls);
                a.calls.sort();
                a.calls.dedup();
                a
            }),
            _ => None,
        };
        if let Some(fact) = joined {
            self.local.insert(func.clone(), fact);
        }
    }

    /// Make the final fact of `func` its local one again (before propagation).
    pub(crate) fn reset(&mut self, func: &FuncKey) {
        match self.local.get(func) {
            Some(fact) => self.resolved.insert(func.clone(), fact.clone()),
            None => self.resolved.remove(func),
        };
    }
}

/// Where a new builtin container an instruction defines comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source<'k> {
    /// Built as the builtin class itself: a display, a comprehension, or a call of the class or
    /// of `sorted`.
    Built(ContainerKind),
    /// A copy the catalog describes (`x.copy()`, `copy.copy(x)`, `os.environ.copy()`) or a
    /// slice of a list or `bytearray`, of the kind its inferred type names.
    Copied(ContainerKind),
    /// What these project functions return (the getters of a property read); `complete`: they
    /// are every implementation the call or the read can run.
    Calls { keys: &'k [FuncKey], complete: bool },
}

/// The builtin calls that make a container of their own kind.
const CONSTRUCTORS: &[(&str, ContainerKind)] = &[
    ("builtins.list", ContainerKind::List),
    ("builtins.sorted", ContainerKind::List),
    ("builtins.dict", ContainerKind::Dict),
    ("builtins.set", ContainerKind::Set),
    ("builtins.bytearray", ContainerKind::Bytearray),
    ("collections.deque", ContainerKind::Deque),
];

/// The source of the object the instruction `inst` defines: `callee` is what a call (or a
/// property read) resolves to, `complete` whether that is every implementation it can run,
/// `result` the defined value's inferred value, and `class_of` the inferred class of an operand.
pub fn source<'k, 't>(
    inst: &InstKind,
    callee: Option<&'k Callee>,
    complete: bool,
    result: Option<&Val>,
    class_of: impl Fn(VarId) -> Option<&'t str>,
    kb: &EffectiveEcosystemKb,
) -> Option<Source<'k>> {
    let result_kind = || match result.map(Val::closed) {
        Some(Val::Inst(class, _)) => ContainerKind::of_class(class),
        _ => None,
    };
    match (inst, callee) {
        (InstKind::AllocBuiltin { kind, .. }, _) => match kind {
            BuiltinKind::List => Some(Source::Built(ContainerKind::List)),
            BuiltinKind::Dict => Some(Source::Built(ContainerKind::Dict)),
            BuiltinKind::Set => Some(Source::Built(ContainerKind::Set)),
            _ => None,
        },
        (InstKind::DictLiteral { .. }, _) => Some(Source::Built(ContainerKind::Dict)),
        (
            InstKind::SubscriptLoad {
                obj,
                is_slice: true,
                ..
            },
            _,
        ) => class_of(*obj)
            .and_then(ContainerKind::of_class)
            .filter(|k| matches!(k, ContainerKind::List | ContainerKind::Bytearray))
            .map(Source::Copied),
        // A call of a class returns the new instance, not what its `__init__` returns, which is
        // `None` in a program that runs (a value makes the construction raise `TypeError`).
        (
            InstKind::Call { .. } | InstKind::MethodCall { .. } | InstKind::AttrLoad { .. },
            Some(Callee::Project(keys, _)),
        ) if !keys.is_empty() => {
            (!keys.iter().any(is_init)).then_some(Source::Calls { keys, complete })
        }
        (
            InstKind::Call {
                args,
                kwargs,
                star_from,
                ..
            }
            | InstKind::MethodCall {
                args,
                kwargs,
                star_from,
                ..
            },
            Some(Callee::External(symbol)),
        ) => {
            if let Some((_, kind)) = CONSTRUCTORS.iter().find(|(s, _)| s == symbol) {
                return Some(Source::Built(*kind));
            }
            // An argument besides the value copied may be handed the copy: `copy.deepcopy` keeps
            // it in its `memo`.
            if args.len() > 1 || !kwargs.is_empty() || star_from.is_some() {
                return None;
            }
            kb.lookup(symbol)
                .and_then(|e| e.copy_sanitizer)
                .and_then(|_| result_kind())
                .map(Source::Copied)
        }
        _ => None,
    }
}

/// Whether the new object `kind` makes starts empty: an empty display, or a container class
/// `callee` names called without arguments (`defaultdict(list)` with its factory only).
pub fn starts_empty(kind: &InstKind, callee: &str) -> bool {
    match kind {
        InstKind::AllocBuiltin { elems, .. } => elems.is_empty(),
        InstKind::DictLiteral { entries, .. } => entries.is_empty(),
        InstKind::Call { args, kwargs, .. } | InstKind::MethodCall { args, kwargs, .. } => {
            kwargs.is_empty()
                && match callee.rsplit('.').next().unwrap_or(callee) {
                    "list" | "dict" | "set" | "OrderedDict" | "Counter" | "deque" => {
                        args.is_empty()
                    }
                    "defaultdict" => args.len() <= 1,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Whether `v` is a result computed from the arguments (`Schema(raw)`, `{"name": key}`), not an
/// argument as it is nor a new object built from none of them (`[]`, `State()`).
pub(crate) fn computes(shape: &FnShape<'_>, derived: &FxHashSet<VarId>, v: VarId) -> bool {
    derived.contains(&v) && !matches!(shape.def(shape.copy_root(v)), Def::Param)
}

fn is_init(k: &FuncKey) -> bool {
    k.qualname.rsplit('.').next() == Some("__init__")
}

/// The function's local [`FreshReturn`], when every value it returns is a new builtin container
/// that nothing in it may keep. `facts` is the summary of its own facts so far, `source_of` is
/// [`source`] of the instruction defining a value, and `inspects(block, index)` says whether
/// the call there only inspects its arguments and returns nothing that holds them.
pub(crate) fn fresh_return<'k>(
    shape: &FnShape<'_>,
    facts: &EffectSummary,
    live: &Live,
    source_of: impl Fn(VarId) -> Option<Source<'k>>,
    inspects: impl Fn(BlockId, u32) -> bool,
) -> Option<FreshReturn> {
    let f = shape.f;
    if f.kind != FunctionKind::Sync
        || f.is_module_body
        || f.is_class_body
        || facts.is_generator
        || facts.decorator_may_replace()
        || !f.a1_hazards.is_empty()
    {
        return None;
    }
    let returned = live.returned(f)?;
    let budget = Budget::of_function("MUT119 fresh return", f);
    let mut fact = FreshReturn {
        kind: None,
        built: true,
        calls: Vec::new(),
    };
    let mut made = Vec::new();
    let passes = |v: VarId| match shape.def(v) {
        Def::Phi(..) => true,
        _ => matches!(shape.inst(v).map(|i| &i.kind), Some(InstKind::Copy { .. })),
    };
    // Back through copies and phis (along the edges a run can take) to where each value is made.
    let back = reach(
        &budget,
        returned,
        |v, out| match shape.def(v) {
            Def::Phi(b, i) => out.extend(
                f.block(b).phis[i as usize]
                    .incoming
                    .iter()
                    .filter(|(from, _)| live.edge(*from, b))
                    .map(|(_, x)| *x),
            ),
            _ => out.extend(shape.inst(v).iter().flat_map(|i| i.kind.operands())),
        },
        |v| {
            if passes(v) {
                return Visit::Expand;
            }
            match source_of(v) {
                Some(s) if fact.add(s) => {
                    made.push(v);
                    Visit::Prune
                }
                _ => Visit::Stop(()),
            }
        },
    );
    if back.open_means(Some(())).is_some() || fact.kind.is_none() && fact.calls.is_empty() {
        return None;
    }
    // Forward from where they are made, through copies, phis, in-place operators (which return
    // their left operand), and the views and iterators the object's methods return: every use
    // must keep nothing.
    let held = reach(
        &budget,
        made,
        |v, out| {
            for u in shape.readers(v) {
                match *u {
                    Use::Phi(b, i) => out.push(f.block(b).phis[i as usize].dst),
                    Use::Inst(b, i) => match &f.block(b).insts[i as usize].kind {
                        InstKind::Copy { dst, .. } => out.push(*dst),
                        InstKind::BinOp {
                            dst,
                            in_place: true,
                            ..
                        } => out.push(*dst),
                        InstKind::MethodCall { dst, method, .. }
                            if returns_container_view(method) =>
                        {
                            out.push(*dst);
                        }
                        _ => {}
                    },
                    Use::Terminator(_) => {}
                }
            }
        },
        |v| {
            if shape
                .readers(v)
                .iter()
                .all(|u| keeps_nothing(shape, *u, v, &inspects))
            {
                Visit::Expand
            } else {
                Visit::Stop(())
            }
        },
    );
    if held.open_means(Some(())).is_some() {
        return None;
    }
    fact.calls.sort();
    fact.calls.dedup();
    // The local fact keeps the list for the whole run.
    fact.calls.shrink_to_fit();
    Some(fact)
}

/// Whether the use `u` of `v` keeps the object `v` holds nowhere but in the values the forward
/// walk follows.
fn keeps_nothing(
    shape: &FnShape<'_>,
    u: Use,
    v: VarId,
    inspects: &impl Fn(BlockId, u32) -> bool,
) -> bool {
    let f = shape.f;
    let (b, i) = match u {
        Use::Phi(..) => return true,
        Use::Terminator(b) => return !matches!(f.block(b).terminator, Terminator::Raise(_)),
        Use::Inst(b, i) => (b, i),
    };
    // `v` is the operand `at` and none of `others`.
    let only =
        |at: &VarId, mut others: std::slice::Iter<'_, VarId>| *at == v && others.all(|o| *o != v);
    let passes = |kwargs: &[(Option<String>, VarId)]| kwargs.iter().all(|(_, a)| *a != v);
    match &f.block(b).insts[i as usize].kind {
        // The iterator a loop makes holds the object, but only the loop's `IterNext` reads it,
        // and it dies with the frame.
        InstKind::Copy { .. }
        | InstKind::Compare { .. }
        | InstKind::UnaryOp { .. }
        | InstKind::Convert { .. }
        | InstKind::Format { .. }
        | InstKind::MakeIter { .. }
        | InstKind::Delete { .. } => true,
        // A view, an iterator, or a bound method holds its container: a method keeps nothing
        // when it returns none of it, or a view or an iterator the forward walk follows.
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } => {
            only(recv, args.iter())
                && passes(kwargs)
                && (result_detached_from_container(method) || returns_container_view(method))
        }
        InstKind::Call {
            callee_var, kwargs, ..
        } => *callee_var != Some(v) && passes(kwargs) && inspects(b, i),
        // A key is handed to the special method of the object it indexes, which may keep it.
        InstKind::SubscriptLoad { obj, index, .. }
        | InstKind::SubscriptDelete { obj, index, .. } => {
            only(obj, std::slice::from_ref(index).iter())
        }
        InstKind::SubscriptStore {
            obj, index, value, ..
        } => only(obj, [*index, *value].iter()),
        InstKind::BinOp {
            lhs,
            rhs,
            in_place: true,
            ..
        } => only(lhs, std::slice::from_ref(rhs).iter()),
        _ => false,
    }
}
