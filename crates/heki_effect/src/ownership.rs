//! `MUT112` ownership: whether the object a value
//! holds is one the function makes itself, state that outlives the call, or a parameter, path
//! by path.
//!
//! [`source`] tells what the instruction defining a value makes of it. `heki_rules` applies it
//! forward over a function's values; the extractor applies it backward, from the values a
//! function returns ([`origins_of`]), into [`EffectSummary::return_origins`] and the calls whose
//! results they may be, which propagation resolves with what those calls return: a call's
//! result is classified across functions, through any number of wrappers and nested calls.
//!
//! [`EffectSummary::return_origins`]: crate::EffectSummary::return_origins

mod slots;
pub use slots::{SlotRead, Slots};

use crate::guards::{NeedAtCall, need_at_call_typed};
use crate::readonly::{self, COPY_METHODS, SLICE_COPYING_TYPES};
use crate::resolver::Callee;
use crate::{BoundCallee, CallSite, InputGuard};
use heki_ast::Span;
use heki_ir::walk::{Budget, Visit, reach};
use heki_ir::{BuiltinKind, DictEntry, Inst, InstKind, IrFunction, PhiNode, VarId};
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// The kinds of object a value may hold, path by path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Origins {
    /// A new object made during the call: a display, a comprehension, a copy, a constructor's
    /// result, an operator's result.
    pub new: bool,
    /// State that outlives the call: an attribute, a global, a closure cell, an element of a
    /// parameter or of such state, or what a memoizing function returns.
    pub held: bool,
    /// Parameters (bit `i`: parameter `i < 64`) it may be, as themselves.
    pub params: u64,
    /// Parameters it may be an element of (an item, an attribute, an iteration step): the
    /// caller's argument holds it.
    pub elements: u64,
}

impl Origins {
    /// What either value may be.
    pub fn join(&mut self, other: Self) {
        self.new |= other.new;
        self.held |= other.held;
        self.params |= other.params;
        self.elements |= other.elements;
    }

    /// What an element of a value of these origins may be: an element of a parameter it may be,
    /// or held state (an element of a new object is of unknown origin).
    pub fn element(self) -> Self {
        Self {
            held: self.held,
            elements: self.params | self.elements,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A project call of the same function whose result an object may be (`MUT112`), by the span
/// of the call site: the result itself, or an element of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResultOf {
    pub span: Span,
    pub element: bool,
}

/// What an object may be as the function holding it sees it (`MUT112`): the origins it knows,
/// the project calls whose results it may be, which propagation resolves with what their
/// callees return, and the phis it may be, by their positions in the function's
/// `ReturnOrigins::nodes` (each phi is walked once, for every value that may be it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LocalOrigins {
    pub known: Origins,
    pub results: Vec<ResultOf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<u32>,
    /// The one item of a module global that every held object the walk found is ([`HeldSlot`]),
    /// when there is one: none when it found no held object or one kept elsewhere. Propagation
    /// clears it for a returned value when a call or phi it may be adds held state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_in: Option<HeldSlot>,
}

/// An item of a module global at a constant string key (`_cache["hosts"]`): the object it holds
/// is held state, which a removal of the item (`_cache.pop("hosts")`, `del _cache["hosts"]`)
/// leaves held by no one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HeldSlot {
    pub global: String,
    pub key: String,
}

impl LocalOrigins {
    pub fn is_empty(&self) -> bool {
        // The item a held object is says nothing without `known`, which counts the object.
        let Self {
            known,
            results,
            nodes,
            held_in: _,
        } = self;
        known.is_empty() && results.is_empty() && nodes.is_empty()
    }
}

/// `MUT112`'s facts of one function ([`EffectSummary::return_origins`]): what the object it
/// returns may be, and what each phi its origin walks meet may be.
///
/// [`EffectSummary::return_origins`]: crate::EffectSummary::return_origins
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReturnOrigins {
    /// The returned object: its known origins, path by path (propagation adds what the project
    /// calls in `results` return), the project calls whose results it may be, and the phis it
    /// may be (local).
    pub returned: LocalOrigins,
    /// What each phi the origin walks of the function meet may be, at the positions that
    /// [`LocalOrigins::nodes`] and the arguments' [`crate::RareOrigin::origins`] name, each walked
    /// once (local).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<LocalOrigins>,
    /// The returned values grouped by the tests of parameters themselves that hold where each
    /// is returned ([`ReturnWay`]), when a group has such a test: a call whose arguments decide
    /// a test of a way against it does not get what that way returns ([`Self::at_call`]).
    /// Together they return what [`Self::returned`] does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<ReturnWay>,
}

/// The values a function returns where the tests `needs` of its parameters hold
/// ([`ReturnOrigins::ways`]), and what they may be (propagation adds what the project calls in
/// `origins.results` return).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReturnWay {
    pub needs: Vec<InputGuard>,
    pub origins: LocalOrigins,
}

/// The facts of a function that returns nothing `MUT112` knows of.
pub(crate) static NO_RETURN_ORIGINS: ReturnOrigins = ReturnOrigins {
    returned: LocalOrigins {
        known: Origins {
            new: false,
            held: false,
            params: 0,
            elements: 0,
        },
        results: Vec::new(),
        nodes: Vec::new(),
        held_in: None,
    },
    nodes: Vec::new(),
    ways: Vec::new(),
};

impl ReturnOrigins {
    pub fn is_empty(&self) -> bool {
        // The ways together return what `returned` does.
        let Self {
            returned,
            nodes,
            ways: _,
        } = self;
        returned.is_empty() && nodes.is_empty()
    }

    /// Clear the places of the calls whose results the function returns: the function's own
    /// call sites, which propagation resolves for it alone (callers read [`Self::at_call`]).
    pub(crate) fn without_locations(&mut self) {
        let ways = self.ways.iter_mut().map(|w| &mut w.origins);
        for local in std::iter::once(&mut self.returned)
            .chain(&mut self.nodes)
            .chain(ways)
        {
            for result in &mut local.results {
                result.span = Span { start: 0, end: 0 };
            }
        }
    }

    /// What the object the function returns may be at the call at `site` binding `bc`: what the
    /// ways the call's arguments do not decide against return ([`guards::need_at_call`]). A test
    /// the call cannot decide leaves its way taken.
    pub fn at_call(&self, site: &CallSite, bc: &BoundCallee) -> Origins {
        self.at_call_given(site, bc, None, &|_| false)
    }

    /// [`Self::at_call`], where `annotated` gives the MRO of the class the annotation of the
    /// caller's parameter (by position) names: a test of a parameter the caller passes as itself
    /// is decided by it, and an `isinstance` test of a container ABC by the family of the
    /// argument's class ([`crate::guards::need_at_call_typed`]). The caller also knows the tests
    /// `fails` answers true for to fail at the call (the exception an `except` clause binds is an
    /// instance of no class an earlier clause of its `try` names).
    pub fn at_call_typed(
        &self,
        site: &CallSite,
        bc: &BoundCallee,
        annotated: &dyn Fn(u8) -> Option<Vec<String>>,
        fails: &dyn Fn(&InputGuard) -> bool,
    ) -> Origins {
        self.at_call_given(site, bc, Some(annotated), fails)
    }

    fn at_call_given(
        &self,
        site: &CallSite,
        bc: &BoundCallee,
        annotated: Option<&dyn Fn(u8) -> Option<Vec<String>>>,
        fails: &dyn Fn(&InputGuard) -> bool,
    ) -> Origins {
        let taken = |w: &&ReturnWay| {
            (w.needs.iter()).all(|n| {
                !fails(n)
                    && !matches!(
                        need_at_call_typed(n, site, bc, annotated),
                        NeedAtCall::Fails
                    )
            })
        };
        if self.ways.iter().all(|w| taken(&w)) {
            return self.returned.known;
        }
        let mut out = Origins::default();
        for w in self.ways.iter().filter(taken) {
            out.join(w.origins.known);
        }
        out
    }
}

/// The phis the origin walks of one function meet ([`origins_of`]), each as itself or as an
/// element: a node walked once, which the walks refer to by its position.
#[derive(Default)]
pub(crate) struct OriginNodes {
    ids: FxHashMap<(VarId, Part), u32>,
    keys: Vec<(VarId, Part)>,
    walked: Vec<LocalOrigins>,
    pending: Vec<u32>,
    /// The values the walks took, each walk counting its own.
    pub(crate) steps: usize,
}

impl OriginNodes {
    fn id(&mut self, key: (VarId, Part)) -> u32 {
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = u32::try_from(self.keys.len()).unwrap_or(u32::MAX);
        self.ids.insert(key, id);
        self.keys.push(key);
        self.walked.push(LocalOrigins::default());
        self.pending.push(id);
        id
    }

    /// A node met and not walked yet, with the value and part to walk from.
    pub(crate) fn next_pending(&mut self) -> Option<(u32, (VarId, Part))> {
        let id = self.pending.pop()?;
        Some((id, self.keys[id as usize]))
    }

    pub(crate) fn set(&mut self, id: u32, origins: LocalOrigins) {
        self.walked[id as usize] = origins;
    }

    /// The nodes' origins, by position.
    pub(crate) fn into_origins(self) -> Vec<LocalOrigins> {
        self.walked
    }
}

/// State outliving a call that an instruction reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder<'i> {
    /// `obj.<attr>`.
    Attr { obj: VarId, attr: &'i str },
    /// `getattr(obj, name)`: the attribute the operand `name` names.
    NamedAttr { obj: VarId, name: VarId },
    /// A module global or a builtin.
    Global(&'i str),
    /// A variable of an enclosing function.
    Cell(&'i str),
}

/// What the instruction defining a value makes of the object it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source<'i> {
    /// A new object.
    New,
    /// A new object holding the elements of the operands: a shallow copy of them
    /// ([`readonly::copy_of`]).
    Copy(&'i [VarId]),
    /// State that outlives the call.
    Held(Holder<'i>),
    /// The operand's object: a copy of the reference, `typing.cast`, an in-place operator.
    Same(VarId),
    /// An element of the operand: an item, `get` / `pop` / `setdefault`, an iteration step.
    Element(VarId),
    /// An element of the first operand, or the second when the key is missing:
    /// `d.get(k, default)`, `d.pop(k, default)`.
    ElementOr(VarId, VarId),
    /// An attribute, or the operand when it is missing: `getattr(obj, name, default)`.
    HeldOr(Holder<'i>, VarId),
    /// A slice of the operand: a new sequence for the builtin sequences (and a value of unknown
    /// class, far more often a list), possibly a view of it for another class (`numpy`).
    Slice(VarId),
    /// What the project callees return: their summaries say, in propagation.
    Project,
    Unknown,
}

/// Calls of these return a new object.
const NEW_OBJECT_CALLS: &[&str] = &[
    "builtins.list",
    "builtins.dict",
    "builtins.set",
    "builtins.frozenset",
    "builtins.tuple",
    "builtins.bytearray",
    "builtins.sorted",
    "builtins.dict.fromkeys",
    "collections.defaultdict",
    "collections.OrderedDict",
    "collections.Counter",
    "collections.deque",
    "collections.ChainMap",
    "copy.copy",
    "copy.deepcopy",
    "copy.replace",
    "dataclasses.replace",
];

/// Calls of these return an object the library keeps, which other callers get too.
pub(crate) const KEPT_OBJECT_CALLS: &[&str] = &[
    "asyncio.current_task",
    "asyncio.get_event_loop",
    "asyncio.get_event_loop_policy",
    "asyncio.get_running_loop",
    "builtins.globals",
    "decimal.getcontext",
    "importlib.import_module",
    "importlib.reload",
    "inspect.currentframe",
    "inspect.getmodule",
    "logging.getHandlerByName",
    "logging.getLogger",
    "multiprocessing.current_process",
    "multiprocessing.parent_process",
    "sys._getframe",
    "threading.current_thread",
    "threading.main_thread",
];

/// `typing.cast(T, value)` returns `value`.
pub(crate) const CASTS: &[&str] = &["typing.cast", "typing_extensions.cast"];

/// The argument a call of the library function `symbol` with the positional arguments `args`
/// (unpacked from `star_from` on) hands back as itself: the value of `typing.cast(T, value)`, a
/// type annotation in call form that returns its value unchanged at run time. Every reader of "which object is this value" (the alias facts of
/// changes and retention, [`source`], the references a function hands on) takes it from here; a
/// project function returning its parameter on every path is the declarations' answer
/// ([`crate::FunctionDecl::returns_param`]).
pub(crate) fn handed_back(symbol: &str, args: &[VarId], star_from: Option<u8>) -> Option<VarId> {
    const VALUE: usize = 1;
    // `cast(T, *values)` hands back what the unpacking binds to the value, not the iterable.
    let bound = star_from.is_none_or(|s| usize::from(s) > VALUE);
    (CASTS.contains(&symbol) && bound).then(|| args.get(VALUE).copied())?
}

/// What the instruction `kind` of `f` makes of the object its result holds. A call's resolution
/// is `callee`, as is the project `__getitem__` a subscript runs (`None` for any other
/// instruction). `constructs` says the call constructs a project class. `parts` tells the values
/// whose attributes are elements of the object they hold, not state that outlives the call: one
/// the function makes itself ([`made_here`]), or, for what the function returns, one its caller
/// passes it.
pub fn source<'i>(
    f: &IrFunction,
    kind: &'i InstKind,
    callee: Option<&Callee>,
    constructs: bool,
    kb: &EffectiveEcosystemKb,
    parts: &dyn Fn(VarId) -> bool,
) -> Source<'i> {
    let copy = || {
        let callee = callee.unwrap_or(&Callee::Unresolved);
        readonly::copy_of(f, kind, callee, kb).map(|c| {
            if c.deep {
                Source::New
            } else {
                Source::Copy(c.operands)
            }
        })
    };
    match kind {
        InstKind::AllocBuiltin { .. }
        | InstKind::DictLiteral { .. }
        | InstKind::Convert { .. }
        | InstKind::Format { .. }
        | InstKind::BuildString { .. } => copy().unwrap_or(Source::New),
        InstKind::BinOp {
            lhs,
            in_place: true,
            ..
        } => Source::Same(*lhs),
        InstKind::BinOp { .. } => Source::New,
        InstKind::Copy { src, .. } => Source::Same(*src),
        InstKind::LoadGlobal { name, .. } => Source::Held(Holder::Global(name)),
        InstKind::LoadDeref { name, .. } => Source::Held(Holder::Cell(name)),
        InstKind::AttrLoad { obj, .. } if parts(*obj) => Source::Element(*obj),
        InstKind::AttrLoad { obj, attr, .. } => Source::Held(Holder::Attr { obj: *obj, attr }),
        // `obj[k]` is what `obj.__getitem__(k)` returns.
        InstKind::SubscriptLoad { .. } if matches!(callee, Some(Callee::Project(..))) => {
            Source::Project
        }
        InstKind::SubscriptLoad {
            obj,
            is_slice: true,
            ..
        } => Source::Slice(*obj),
        InstKind::SubscriptLoad { obj, .. } => Source::Element(*obj),
        InstKind::MakeIter { iterable, .. } => Source::Same(*iterable),
        InstKind::IterNext { iter, .. } => Source::Element(*iter),
        InstKind::Call { callee: name, .. } if name.starts_with("__comp_") => Source::New,
        InstKind::Call {
            args, star_from, ..
        }
        | InstKind::MethodCall {
            args, star_from, ..
        } => {
            if constructs {
                return Source::New;
            }
            if let Some(Callee::Project(..)) = callee {
                return Source::Project;
            }
            if let Some(copied) = copy() {
                return copied;
            }
            let symbol = match callee {
                Some(Callee::External(s)) => s.as_str(),
                _ => "",
            };
            if NEW_OBJECT_CALLS.contains(&symbol)
                || kb
                    .lookup(symbol)
                    .is_some_and(|e| e.copy_sanitizer.is_some())
            {
                return Source::New;
            }
            if let Some(value) = handed_back(symbol, args, *star_from) {
                return Source::Same(value);
            }
            // `getattr(*spec)` names neither its object nor its default: unknown.
            if symbol == "builtins.getattr"
                && let [obj, name, ..] = args.as_slice()
            {
                let held = Holder::NamedAttr {
                    obj: *obj,
                    name: *name,
                };
                return match (args.get(2), parts(*obj)) {
                    (Some(default), true) => Source::ElementOr(*obj, *default),
                    (Some(default), false) => Source::HeldOr(held, *default),
                    (None, true) => Source::Element(*obj),
                    (None, false) => Source::Held(held),
                };
            }
            match kind {
                InstKind::MethodCall { recv, method, .. } => method_source(*recv, method, args),
                _ => Source::Unknown,
            }
        }
        _ => Source::Unknown,
    }
}

/// The one value the instruction `kind` of `f` copies, shallowly or deeply, with the call's
/// resolution `callee` ([`readonly::copy_of`]): the receiver of a copy method (`x.copy()`), or
/// the argument of a copying call given it alone (`list(x)`, `copy.deepcopy(x)`).
pub fn copied_operand(
    f: &IrFunction,
    kind: &InstKind,
    callee: Option<&Callee>,
    kb: &EffectiveEcosystemKb,
) -> Option<VarId> {
    let callee = callee.unwrap_or(&Callee::Unresolved);
    let copy = readonly::copy_of(f, kind, callee, kb)?;
    copy.operands
        .first()
        .copied()
        .filter(|_| copy.operands.len() == 1)
}

/// The [`source`] of an instruction, given the values that hold an object the function makes
/// itself ([`made_here`]).
pub type SourceGiven<'i, 'f> = dyn Fn(&'i Inst, &dyn Fn(VarId) -> bool) -> Source<'i> + 'f;

/// Whether the object a variable holds is one the function makes itself: `root`, the value the
/// variable copies through any number of copies, is defined as a new object. Whether an
/// instruction makes a new object never depends on what its operands hold, so `source_of` is
/// asked with none made here, and the question does not go on through the operands
/// (`x = x.child`, thousands deep).
pub fn made_here<'i>(
    root: VarId,
    defs: &FxHashMap<VarId, &'i Inst>,
    source_of: &SourceGiven<'i, '_>,
) -> bool {
    defs.get(&root)
        .is_some_and(|inst| matches!(source_of(inst, &|_| false), Source::New | Source::Copy(_)))
}

/// [`source`] of a method call outside the project, by the method's name.
fn method_source<'i>(recv: VarId, method: &str, args: &[VarId]) -> Source<'i> {
    if COPY_METHODS.contains(&method) {
        return Source::New;
    }
    match (method, args) {
        ("get" | "pop", [_, default, ..]) => Source::ElementOr(recv, *default),
        ("get" | "pop" | "__getitem__" | "setdefault", [_, ..]) => Source::Element(recv),
        _ => Source::Unknown,
    }
}

/// Whether a slice of an object of class `class` (`None`: unknown) is a new sequence.
pub fn slice_copies(class: Option<&str>) -> bool {
    class.is_none_or(|c| SLICE_COPYING_TYPES.contains(&c))
}

/// Methods that keep the object handed to them in their receiver (as an element, or the default
/// of `setdefault`).
pub const STORING_METHODS: &[&str] = &["append", "appendleft", "insert", "add", "setdefault"];

/// Where an instruction stores an object: in another object (a display, an attribute, an item,
/// `setattr`, a container method), in a global, or in a closure cell. The object is part of that
/// state from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place<'i> {
    Object(VarId),
    Global(&'i str),
    Cell(&'i str),
}

/// What an object is under in the one holding it: an attribute, the key of a mapping, or the
/// position in a tuple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key<'i> {
    Attr(&'i str),
    Item(&'i str),
    Position(i64),
}

/// A value an instruction stores ([`stores`]).
#[derive(Debug, Clone, Copy)]
pub struct Store<'i> {
    pub value: VarId,
    pub place: Place<'i>,
    /// What the value is under there, when the code says so.
    pub key: Option<Key<'i>>,
    /// The items of the value are stored, not itself (`[*xs]`).
    pub items: bool,
    /// The instruction makes the object it stores in.
    pub made: bool,
    /// The items of another object, or an argument a call names by keyword: for a reader of any
    /// object that may be held, not for one that says which object is held where.
    pub loose: bool,
}

impl<'i> Store<'i> {
    /// The constant key of an item the function stores in an object that is there
    /// (`d["k"] = v`, `d.setdefault("k", v)`).
    pub fn item_key(&self) -> Option<&'i str> {
        match self.key {
            Some(Key::Item(key)) if !self.made => Some(key),
            _ => None,
        }
    }
}

/// The values the instruction `kind` of `f` stores, and where. `str_const` gives the constant a
/// variable holds.
pub fn stores<'i>(
    f: &IrFunction,
    kind: &'i InstKind,
    str_const: &dyn Fn(VarId) -> Option<&'i str>,
) -> Vec<Store<'i>> {
    let into = |holder: VarId, value: VarId, key: Option<Key<'i>>| Store {
        value,
        place: Place::Object(holder),
        key,
        items: false,
        made: false,
        loose: false,
    };
    let items_of = |holder: VarId, from: VarId| Store {
        items: true,
        loose: true,
        ..into(holder, from, None)
    };
    let keyword = |holder: VarId, (name, value): &'i (Option<String>, VarId)| Store {
        key: name.as_deref().map(Key::Item),
        items: name.is_none(),
        ..items_of(holder, *value)
    };
    let item = |key: VarId| str_const(key).map(Key::Item);
    match kind {
        InstKind::AttrStore { obj, attr, value } => {
            vec![into(*obj, *value, Some(Key::Attr(attr)))]
        }
        InstKind::SubscriptStore {
            obj,
            key_const,
            value,
            is_slice,
            ..
        } => vec![Store {
            items: *is_slice,
            ..into(*obj, *value, key_const.as_deref().map(Key::Item))
        }],
        InstKind::StoreGlobal { name, value } => vec![Store {
            place: Place::Global(name),
            ..into(*value, *value, None)
        }],
        InstKind::StoreDeref { name, value } => vec![Store {
            place: Place::Cell(name),
            ..into(*value, *value, None)
        }],
        InstKind::AllocBuiltin { dst, kind, elems } => {
            let unpacked = |v: &VarId| f.is_unpacked(*v);
            let placed = *kind == BuiltinKind::Tuple && !elems.iter().any(unpacked);
            (elems.iter().zip(0..))
                .map(|(v, i)| Store {
                    items: unpacked(v),
                    made: true,
                    ..into(*dst, *v, placed.then_some(Key::Position(i)))
                })
                .collect()
        }
        InstKind::DictLiteral { dst, entries } => (entries.iter())
            .map(|e| Store {
                made: true,
                ..match e {
                    DictEntry::KeyValue { key, value } => into(*dst, *value, item(*key)),
                    DictEntry::Unpack { dict } => items_of(*dst, *dict),
                }
            })
            .collect(),
        InstKind::BinOp {
            lhs,
            rhs,
            in_place: true,
            ..
        } => vec![items_of(*lhs, *rhs)],
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } => match method.as_str() {
            "extend" | "extendleft" | "update" => {
                let from = args.iter().map(|v| items_of(*recv, *v));
                from.chain(kwargs.iter().map(|k| keyword(*recv, k)))
                    .collect()
            }
            storing if STORING_METHODS.contains(&storing) => {
                let key = args.first().filter(|_| storing == "setdefault");
                let value = args.last().into_iter();
                (value.map(|v| into(*recv, *v, key.and_then(|k| item(*k))))).collect()
            }
            _ => Vec::new(),
        },
        InstKind::Call {
            dst,
            callee,
            args,
            kwargs,
            ..
        } => match (callee.as_str(), args.as_slice()) {
            ("setattr", [obj, _, value]) => vec![into(*obj, *value, None)],
            ("dict", _) => (kwargs.iter())
                .map(|k| Store {
                    made: true,
                    ..keyword(*dst, k)
                })
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The blocks of a function a run can reach and the edges it can take: a branch on a constant
/// takes one side (`while True:` never leaves at its header), and a block only such an untaken
/// edge leads to never runs. Exception edges are taken.
pub struct Live {
    blocks: Vec<bool>,
    dead: FxHashSet<(heki_ir::BlockId, heki_ir::BlockId)>,
}

impl Live {
    pub fn of(f: &heki_ir::IrFunction, defs: &FxHashMap<VarId, &Inst>) -> Self {
        let dead = dead_edges(f, defs);
        let mut blocks = vec![false; f.blocks.len()];
        let mut stack: Vec<heki_ir::BlockId> = f.blocks.first().map(|b| b.id).into_iter().collect();
        while let Some(b) = stack.pop() {
            let i = b.0 as usize;
            if i >= blocks.len() || blocks[i] {
                continue;
            }
            blocks[i] = true;
            let block = f.block(b);
            stack.extend(
                block
                    .terminator
                    .successors()
                    .into_iter()
                    .filter(|to| !dead.contains(&(b, *to)))
                    .chain(block.exc_target),
            );
        }
        Self { blocks, dead }
    }

    /// The blocks and edges of `f` a run reaches where it also never takes the edges `untaken`
    /// (`from`, `to`).
    pub fn without(
        &self,
        f: &heki_ir::IrFunction,
        untaken: impl IntoIterator<Item = (heki_ir::BlockId, heki_ir::BlockId)>,
    ) -> Self {
        let mut dead = self.dead.clone();
        dead.extend(untaken);
        let mut blocks = vec![false; f.blocks.len()];
        let next = |b: heki_ir::BlockId, out: &mut Vec<heki_ir::BlockId>| {
            let block = f.block(b);
            let successors = block.terminator.successors().into_iter();
            out.extend(successors.filter(|to| !dead.contains(&(b, *to))));
            out.extend(block.exc_target);
        };
        // One step per block, which the budget of the function covers: the walk ends.
        let budget = Budget::of_function("heki_effect::ownership::Live::without", f);
        let entry = f.blocks.first().map(|b| b.id);
        let walked = reach(&budget, entry, next, |b| {
            blocks[b.0 as usize] = true;
            Visit::<()>::Expand
        });
        debug_assert!(!walked.is_open());
        Self { blocks, dead }
    }

    /// Whether a run can reach `b`.
    pub fn block(&self, b: heki_ir::BlockId) -> bool {
        self.blocks[b.0 as usize]
    }

    /// Whether a run can take the edge `from -> to`.
    pub fn edge(&self, from: heki_ir::BlockId, to: heki_ir::BlockId) -> bool {
        self.block(from) && !self.dead.contains(&(from, to))
    }

    /// The values `f` returns, or `None` when a run may end without returning one.
    pub(crate) fn returned(&self, f: &IrFunction) -> Option<Vec<VarId>> {
        let mut returned = Vec::new();
        for b in f.blocks.iter().filter(|b| self.block(b.id)) {
            match b.terminator {
                heki_ir::Terminator::Return(Some(v)) => returned.push(v),
                heki_ir::Terminator::Return(None) => return None,
                _ => {}
            }
        }
        Some(returned)
    }
}

/// The edges of `f` a branch on a constant never takes, by `(from, to)` block.
fn dead_edges(
    f: &heki_ir::IrFunction,
    defs: &FxHashMap<VarId, &Inst>,
) -> FxHashSet<(heki_ir::BlockId, heki_ir::BlockId)> {
    let mut out = FxHashSet::default();
    for b in &f.blocks {
        let heki_ir::Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = b.terminator
        else {
            continue;
        };
        if let Some(InstKind::Const {
            literal: heki_ir::ConstLiteral::Bool(taken),
            ..
        }) = defs.get(&cond).map(|i| &i.kind)
        {
            out.insert((b.id, if *taken { else_bb } else { then_bb }));
        }
    }
    out
}

/// What a parameter is to the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamRole {
    /// Parameter `i`: the caller's object.
    Plain(u8),
    /// `*args` / `**kwargs`: a new tuple or dict holding the caller's objects.
    Packed,
}

/// What the function stores where, per stored value: the place, the block of the store, and the
/// constant string key of an item store (`c["k"] = v`).
pub(crate) type Kept<'i> = FxHashMap<VarId, Vec<(Place<'i>, heki_ir::BlockId, Option<&'i str>)>>;

/// A root of the backward walk: a value and its part, and the block it is returned from (none
/// when it is not a return, or is met through a phi node, which every store may reach).
pub(crate) type Root = (VarId, Part, Option<heki_ir::BlockId>);

/// A value of the backward walk: the object itself, or one of its elements.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    Object,
    Element,
}

/// The origins of the objects the `roots` hold: a walk back through copies, phis (along the
/// edges a run can take, `live`), casts, in-place operators, iterations, items, and the
/// defaults of `get` / `pop` / `getattr`, which classifies what each value's definition
/// ([`source`] by `source_of`) or parameter (`param_of`) makes of it. An element of a new object
/// is of unknown origin, one of a parameter is the caller's, and one of held state is held; an
/// object the function stores in another (`kept`, through copies and phis) is an element of that
/// one, and one stored in a global or a closure cell is held; a root returned from a block
/// (`at`) takes only the stores that can run before it (`reaches`). A project call's result is one of
/// the `results`, which propagation resolves with what its callees return. A phi other than a
/// root is one of the `nodes` ([`OriginNodes`]), walked once from it. Where every held object
/// found is the item of a module global at one constant key, read there (`G["k"]`,
/// `G.get("k")`) or stored there (`G["k"] = v`), that item is `held_in`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn origins_of<'i>(
    defs: &FxHashMap<VarId, &'i Inst>,
    phis: &FxHashMap<VarId, (heki_ir::BlockId, &PhiNode)>,
    live: &Live,
    roots: &[Root],
    source_of: impl Fn(&'i Inst) -> Source<'i>,
    param_of: impl Fn(VarId) -> Option<ParamRole>,
    slice_copies: impl Fn(VarId) -> bool,
    kept: &Kept<'i>,
    reaches: impl Fn(heki_ir::BlockId, heki_ir::BlockId) -> bool,
    nodes: &mut OriginNodes,
) -> LocalOrigins {
    let mut out = LocalOrigins::default();
    // Each value with the constant key the object sought is an item of it at, when the walk
    // stepped into its items through one (`G["k"]`): the item of a global it may be.
    let mut seen: FxHashSet<(Root, Option<&str>)> = FxHashSet::default();
    let mut work: Vec<(Root, Option<&str>)> = roots.iter().map(|r| (*r, None)).collect();
    // Per held object found, the item of a global it is (`None`: one held elsewhere), and
    // whether an object stored somewhere may have another holder too.
    let mut slots: Vec<Option<(&str, &str)>> = Vec::new();
    let mut shared = false;
    // Whether `v` holds an object the function makes, through copies of the reference: one it
    // stores in an item is held by that item alone. Each value's answer is kept, so a chain of
    // copies is walked once, however many of its values are asked.
    let sources: std::cell::RefCell<FxHashMap<VarId, Option<Source<'i>>>> = Default::default();
    let source = |v: VarId| {
        let mut chain = Vec::new();
        let mut at = v;
        let found = loop {
            if let Some(&known) = sources.borrow().get(&at) {
                break known;
            }
            chain.push(at);
            match defs.get(&at).map(|i| source_of(i)) {
                Some(Source::Same(w)) => at = w,
                found => break found,
            }
        };
        sources
            .borrow_mut()
            .extend(chain.into_iter().map(|c| (c, found)));
        found
    };
    let fresh = |v: VarId| matches!(source(v), Some(Source::New | Source::Copy(_)));
    while let Some(((var, part, at), key)) = work.pop() {
        if !seen.insert(((var, part, at), key)) {
            continue;
        }
        nodes.steps += 1;
        // The key of the item `var`'s definition reads, for a step into the items of its operand.
        let item = || match part {
            Part::Object => defs.get(&var).and_then(|i| item_key(defs, &i.kind, &fresh)),
            Part::Element => None,
        };
        if let Some(role) = param_of(var) {
            match (role, part) {
                (ParamRole::Plain(i), Part::Object) if i < 64 => out.known.params |= 1u64 << i,
                (ParamRole::Plain(i), Part::Element) if i < 64 => {
                    out.known.elements |= 1u64 << i;
                }
                (ParamRole::Packed, Part::Object) => out.known.new = true,
                _ => slots.push(None),
            }
            continue;
        }
        if let Some(into) = kept.get(&var) {
            let mut stored = false;
            for (place, block, store_key) in into {
                if at.is_some_and(|ret| !reaches(*block, ret)) {
                    continue;
                }
                stored = true;
                match place {
                    Place::Object(c) => {
                        let key = store_key.filter(|_| part == Part::Object);
                        work.push(((*c, Part::Element, None), key));
                    }
                    Place::Global(_) | Place::Cell(_) => slots.push(None),
                }
            }
            if stored {
                // An object the function did not make has another holder as well.
                shared |= part == Part::Object && !fresh(var);
                continue;
            }
        }
        if let Some((block, phi)) = phis.get(&var) {
            if roots.iter().any(|r| (r.0, r.1) == (var, part)) {
                work.extend(
                    phi.incoming
                        .iter()
                        .filter(|(from, _)| live.edge(*from, *block))
                        .map(|(_, v)| ((*v, part, at), key)),
                );
            } else {
                out.nodes.push(nodes.id((var, part)));
            }
            continue;
        }
        let source = defs.get(&var).map_or(Source::Unknown, |i| source_of(i));
        match source {
            Source::New => out.known.new |= part == Part::Object,
            Source::Copy(copied) => match part {
                Part::Object => out.known.new = true,
                Part::Element => {
                    work.extend(copied.iter().map(|v| ((*v, Part::Element, at), None)))
                }
            },
            Source::Held(holder) => slots.push(match holder {
                Holder::Global(g) if part == Part::Element => key.map(|k| (g, k)),
                _ => None,
            }),
            Source::Same(v) => work.push(((v, part, at), key)),
            Source::Element(v) => work.push(((v, Part::Element, at), item())),
            Source::ElementOr(v, default) => {
                work.push(((v, Part::Element, at), item()));
                work.push(((default, part, at), key));
            }
            Source::HeldOr(_, default) => {
                slots.push(None);
                work.push(((default, part, at), key));
            }
            Source::Slice(v) if slice_copies(v) => out.known.new |= part == Part::Object,
            Source::Slice(v) => work.push(((v, part, at), None)),
            Source::Project => out.results.push(ResultOf {
                span: defs[&var].span,
                element: part == Part::Element,
            }),
            Source::Unknown => {}
        }
    }
    // An object the function did not make, stored in the item, may be what a read of the item
    // returns (`G["k"] = shared`, then `return G["k"]`), and so may one it made and stores in
    // another place too (`G["k"] = rows`, `other["k"] = rows`): asked once, by the walk from
    // the returns (only theirs is read). A store in the global under a key heki cannot read
    // (`G[key] = value`) may be one in the item (`maybe`): an object the function did not make
    // stored so counts, and so does one it made and stores so and in another place (or so
    // twice), since such a store may be in another item.
    let item_of = |c: VarId, key: Option<&str>, g: &str, k: &str, maybe: bool| {
        (key == Some(k) || (maybe && key.is_none()))
            && matches!(source(c), Some(Source::Held(Holder::Global(n))) if n == g)
    };
    if roots.iter().any(|r| r.2.is_some())
        && let Some(Some((g, k))) = slots.first()
    {
        shared |= kept.iter().any(|(v, into)| {
            let in_item = |maybe: bool| {
                move |(place, _, key): &(Place<'_>, heki_ir::BlockId, Option<&str>)| {
                    matches!(place, Place::Object(c) if item_of(*c, *key, g, k, maybe))
                }
            };
            into.iter().any(in_item(true))
                && (!fresh(*v) || (into.len() > 1 && !into.iter().all(in_item(false))))
        });
    }
    out.known.held |= !slots.is_empty();
    out.held_in = match slots.split_first() {
        Some((Some((global, key)), rest))
            if !shared && rest.iter().all(|s| *s == Some((global, key))) =>
        {
            Some(HeldSlot {
                global: (*global).to_owned(),
                key: (*key).to_owned(),
            })
        }
        _ => None,
    };
    out
}

/// The constant string key the item load `kind` reads: `obj["k"]`, or `obj.get("k")`,
/// `obj.pop("k")`, `obj.setdefault("k", d)` with the key spelled as a literal. A `setdefault`
/// whose default holds an object the function does not make (`fresh`) may return that object,
/// which another holder keeps as well: no key.
fn item_key<'i>(
    defs: &FxHashMap<VarId, &'i Inst>,
    kind: &'i InstKind,
    fresh: &dyn Fn(VarId) -> bool,
) -> Option<&'i str> {
    match kind {
        InstKind::SubscriptLoad { key_const, .. } => key_const.as_deref(),
        InstKind::MethodCall { method, args, .. }
            if method != "setdefault" || args.get(1).is_none_or(|d| fresh(*d)) =>
        {
            str_const(defs, *args.first()?)
        }
        _ => None,
    }
}

/// The text of the string literal the value `var` holds (`"hosts"`): the key an item method
/// (`get`, `pop`, `setdefault`) names.
pub(crate) fn str_const<'i>(defs: &FxHashMap<VarId, &'i Inst>, var: VarId) -> Option<&'i str> {
    match defs.get(&var).map(|i| &i.kind) {
        Some(InstKind::Const {
            literal: heki_ir::ConstLiteral::Str(k),
            ..
        }) => Some(k.as_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_keeps_every_kind() {
        let mut a = Origins {
            new: true,
            ..Origins::default()
        };
        a.join(Origins {
            held: true,
            params: 0b10,
            ..Origins::default()
        });
        assert_eq!(
            a,
            Origins {
                new: true,
                held: true,
                params: 0b10,
                elements: 0,
            }
        );
        assert!(!a.is_empty());
        assert!(Origins::default().is_empty());
        // An element of a new object is of unknown origin; of a parameter, the caller's.
        assert_eq!(
            a.element(),
            Origins {
                held: true,
                elements: 0b10,
                ..Origins::default()
            }
        );
    }

    #[test]
    fn methods_outside_the_project_by_name() {
        let (r, k, d) = (VarId(1), VarId(2), VarId(3));
        assert_eq!(method_source(r, "get", &[k, d]), Source::ElementOr(r, d));
        assert_eq!(method_source(r, "pop", &[k, d]), Source::ElementOr(r, d));
        assert_eq!(method_source(r, "get", &[k]), Source::Element(r));
        assert_eq!(method_source(r, "setdefault", &[k, d]), Source::Element(r));
        assert_eq!(method_source(r, "copy", &[]), Source::New);
        assert_eq!(method_source(r, "keys", &[]), Source::Unknown);
        assert!(slice_copies(None));
        assert!(slice_copies(Some("builtins.list")));
        assert!(!slice_copies(Some("numpy.ndarray")));
    }
}
