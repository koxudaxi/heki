//! Set iteration order (`EFF112`): where a function takes the order of a set whose elements'
//! hashes change between runs, and where that order goes.
//!
//! - **Set order**: a value is a `set` or `frozenset` by construction (a display, a
//!   comprehension, `set()`, `frozenset()`, a set operator with such an operand, a module
//!   constant bound once to one) or by its inferred type (an annotation, a callee's declared
//!   return type).
//! - **Run-dependent hashes**: its elements are `str` or `bytes` (constants, values of that
//!   inferred type, or the keys of a mapping of `str` keys), or tuples of them: `PYTHONHASHSEED`
//!   randomizes their hashes per process, and with them the iteration order.
//! - **Order taken**: iterating it (a loop or a comprehension: each element), `list()`,
//!   `tuple()`, `iter()`, `enumerate()`, `zip()`, `str.join()`, formatting it, `set.pop()`, or a
//!   generator expression over it; a set holding at most one element on every path to that
//!   point has one order and takes none.
//! - **Order flow**: a value keeps the order of what it is built from through copies, phis,
//!   list, tuple, and dict displays, formatting, string concatenation, `str.join`, `list()` and
//!   the other builtins of [`KEEPING_BUILTINS`], `.items()` / `.keys()` / `.values()`, items read
//!   by position from a sequence that may hold two, and the containers that keep the order it is
//!   appended to or stored in (a list, a deque, a mapping, a stream; a set has an order of its
//!   own, and a key read from a mapping before keeps its place when stored again), and an item
//!   stored under a constant key of a builtin mapping or list and read back under it on a path
//!   from the store ([`Slots`], [`LocalFlow::read_back`]). An element of
//!   the set also passes on to what is computed from it (an attribute, an item looked up by it,
//!   text made from it, a call's result), and text added onto what a loop has built so far holds
//!   the elements in order. `sorted()`, `min()`, `max()` and `list.sort()` with a key telling
//!   every pair apart ([`LocalFlow::key_ties`]), `set()`, `len()`, comparisons, items looked up
//!   by key, and calls heki cannot resolve end it. A sort or pick by a key that may tie two
//!   elements keeps the order of the ties: the flow goes on, and the ends it reaches only past
//!   such a sort name the key ([`OrderTake::ties`]); a set sorted by one takes its order
//!   ([`TakeKind::Sorted`]).
//! - **Ends**: a `return`, an argument a catalog output call writes in order
//!   (`EcosystemEntry::writes_in_order`, with its sorting keyword established false) or the
//!   message of a builtin exception it constructs, an argument of a project call (resolved
//!   through the callee's facts during propagation), and an attribute of an object of a project
//!   class it is stored in, or put in order into the container of. One element at a time reaches
//!   only an output that appends (a stream): a raise for each element names the first that fails.
//! - **Attributes**: a read of an attribute of an object of a project class is a source, as a
//!   call's result is: what it holds is resolved by the rule over the whole index, against the
//!   orders the functions store in the attribute ([`OrderEnd::Stored`],
//!   [`SetOrderFacts::stores_params`]).
//!
//! Each function keeps, IR-free, the ends each source reaches: the orders it takes, its
//! parameters, and the results of its project calls ([`SetOrderFacts::flows`]). Propagation
//! resolves them against the callees' facts into what the function returns in a set's order
//! ([`SetOrderFacts::returns`], [`SetOrderFacts::returns_params`]) and which parameters reach an
//! output ([`SetOrderFacts::writes_params`]); `EFF112` reads the same resolution
//! ([`Resolver`]).

use crate::ownership::Slots;
use crate::resolver::{Callee, func_qualname};
use crate::types::{Args, Elem, Ty};
use crate::{CallHop, EffectSummary, FuncKey, SharedChain, TypeCtx, Val};
use heki_ast::{Place, Span};
use heki_ir::walk::{
    Answer, Budget, Closure, Facts, FnShape, Join, KeySet, Sparse, Use, Visit, fixpoint, reach,
};
use heki_ir::{BinOpKind, BlockId, BuiltinKind, CompareOpKind, Inst, InstKind};
use heki_ir::{IrFunction, Terminator, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// Builtins whose result keeps the order of their arguments.
pub const KEEPING_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.dict",
    "builtins.str",
    "builtins.repr",
    "builtins.ascii",
    "builtins.format",
    "builtins.iter",
    "builtins.next",
    "builtins.enumerate",
    "builtins.zip",
    "builtins.reversed",
    "builtins.bytes",
    "builtins.bytearray",
    // `convert(value, conversion)` is `str()`, `repr()`, or `ascii()` of the value, or the
    // value itself without a conversion (PEP 750).
    "string.templatelib.convert",
];

/// Builtins whose result does not depend on the order of their arguments, or restores one.
pub(crate) const ORDER_FREE_BUILTINS: &[&str] = &[
    "builtins.len",
    "builtins.sorted",
    "builtins.set",
    "builtins.frozenset",
    "builtins.sum",
    "builtins.min",
    "builtins.max",
    "builtins.any",
    "builtins.all",
    "builtins.bool",
    "builtins.hash",
    "builtins.id",
    "builtins.isinstance",
    "builtins.issubclass",
    "builtins.callable",
    "builtins.type",
    "builtins.hasattr",
];

/// Methods of text and containers whose result keeps the order of their receiver, by name: a
/// call heki resolves is decided by its callee ([`LocalFlow::keeping_method`]).
const KEEPING_METHODS: &[&str] = &[
    "items",
    "keys",
    "values",
    "copy",
    "encode",
    "decode",
    "strip",
    "lstrip",
    "rstrip",
    "upper",
    "lower",
    "replace",
    "split",
    "splitlines",
];

/// Methods putting their arguments into their receiver in order.
const FILLING_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "appendleft",
    "update",
    "setdefault",
    "write",
    "writelines",
];

/// The filling methods only a container keeping its insertion order (a list, a deque, a
/// mapping) or a stream has; the others (`insert`, `update`, `setdefault`) also name a set's
/// method or one returning a new value.
const ORDERED_FILLING_METHODS: &[&str] = &["append", "extend", "appendleft", "write", "writelines"];

/// Classes whose instances keep the order items are put into them.
const ORDERED_CONTAINERS: &[&str] = &[
    "builtins.list",
    "builtins.dict",
    "collections.deque",
    "collections.OrderedDict",
    "collections.defaultdict",
    "collections.Counter",
];

/// Mapping classes: an item is read from one by key.
const MAPPINGS: &[&str] = &[
    "builtins.dict",
    "collections.OrderedDict",
    "collections.defaultdict",
    "collections.Counter",
];

/// What a function does with set iteration order ([`EffectSummary::set_order`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetOrderFacts {
    /// The ends each source of the function reaches (local, never propagated).
    pub flows: Vec<OrderFlow>,
    /// The function may return a value in the order of a set: where the order is taken
    /// (propagated through the functions returning it).
    pub returns: Option<Arc<OrderOrigin>>,
    /// The parameters whose order the function may return (propagated).
    pub returns_params: u64,
    /// The parameters whose order may reach an output, with the calls from the function down
    /// to the output call, which is the last hop (propagated).
    pub writes_params: BTreeMap<u8, SharedChain>,
    /// The attributes whose order the function may return, sorted (propagated). What its own
    /// flows decide (an attribute read it returns) is set with the local facts already
    /// ([`attr_facts`]), so propagation adding nothing leaves the summary equal to the local
    /// one, which the index then keeps once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns_attrs: Vec<AttrRef>,
    /// The parameters whose order the function stores in an attribute of an object itself,
    /// each with the attribute, sorted (propagated: the order of an argument a caller hands
    /// it). A parameter stored as it is handed is set with the local facts already, as for
    /// [`Self::returns_attrs`]. A list, not a map of sets: most functions storing one store a
    /// parameter or two (a constructor), and a map's nodes would take ten times the memory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stores_params: Vec<(u8, AttrRef)>,
    /// The places of the tuple displays the function returns (`return names, count`) that hold
    /// an order it returns, when it returns that order in no other way (propagated), by whose
    /// order it is: its own (`None`: taken in it or in a callee, or an attribute's) or a
    /// parameter's. An item a caller reads at another place (`names, count = f()`) holds none
    /// of it. Sorted, and an order returned as a whole value has no entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns_places: Vec<(Option<u8>, u64)>,
}

/// An attribute of the instances of a project class, which keeps the order of what is stored
/// in it for every function reading it there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttrRef {
    pub class: String,
    pub attr: String,
}

impl AttrRef {
    /// The attribute as a report names it (`Field.extra_json`).
    pub fn shown(&self) -> String {
        let class = self.class.rsplit('.').next().unwrap_or(&self.class);
        format!("{class}.{}", self.attr)
    }
}

impl SetOrderFacts {
    /// The facts with every span zeroed, for the Early Cutoff comparison: an edit that only
    /// moves code changes no fact ([`crate::EffectSummary::without_locations`]).
    pub(crate) fn without_locations(&self) -> Self {
        let zero = Span { start: 0, end: 0 };
        let mut out = self.clone();
        for flow in &mut out.flows {
            match &mut flow.source {
                OrderSource::Take(take) => take.span = zero,
                OrderSource::Result { span, .. } | OrderSource::Attr { span, .. } => *span = zero,
                OrderSource::Param(_) => {}
            }
            for end in &mut flow.ends {
                match end {
                    OrderEnd::Return | OrderEnd::ReturnItem(_) => {}
                    OrderEnd::Output { span, .. }
                    | OrderEnd::Stored { span, .. }
                    | OrderEnd::Progress { span, .. }
                    | OrderEnd::Arg { site: span, .. } => *span = zero,
                }
            }
        }
        if let Some(origin) = &mut out.returns {
            let origin = Arc::make_mut(origin);
            origin.at.span = zero;
            crate::zero_hop_spans(&mut origin.via);
        }
        for chain in out.writes_params.values_mut() {
            crate::zero_hop_spans(chain);
        }
        out
    }

    fn is_empty(&self) -> bool {
        self.flows.is_empty()
            && self.returns.is_none()
            && self.returns_params == 0
            && self.writes_params.is_empty()
            && self.returns_attrs.is_empty()
            && self.stores_params.is_empty()
            && self.returns_places.is_empty()
    }

    /// Whether the function returns the order of `whose` (its own: `None`, or a parameter's)
    /// as a whole or at place `item` of the tuple it returns ([`Self::returns_places`]).
    fn returns_at(&self, whose: Option<u8>, item: Option<u8>) -> bool {
        let places =
            (self.returns_places.iter()).find_map(|(w, places)| (*w == whose).then_some(places));
        match (item, places) {
            (Some(i), Some(places)) => places & (1u64 << i) != 0,
            _ => true,
        }
    }
}

/// The ends one source of a function reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderFlow {
    pub source: OrderSource,
    pub ends: Vec<OrderEnd>,
}

/// What a flow starts from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OrderSource {
    /// The function takes a set's order here.
    Take(OrderTake),
    /// What the caller passes for this parameter.
    Param(u8),
    /// What the project call at `span` returns, one of `callees` running there; `recv`: the
    /// project classes the receiver bound to a method's `self` may be an instance of.
    Result {
        span: Span,
        callees: Vec<FuncKey>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recv: Vec<String>,
        /// The place of the result this flow reads its item at (`names, count = f()`), when it
        /// reads one: it holds what a callee returning a tuple put there.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<u8>,
    },
    /// What the attribute read at `span` holds: the attribute of one of the project classes
    /// its object may be an instance of.
    Attr { span: Span, attrs: Vec<AttrRef> },
}

/// Where and how a function takes a set's order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OrderTake {
    pub span: Span,
    pub how: TakeKind,
    /// The key of a sort or a pick on the way (`sorted(..., key=str.lower)`) that may give two
    /// elements the same key: a stable sort keeps them in the order taken (`""`: a key heki
    /// does not name). `None`: the order reaches the end without such a sort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ties: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeKind {
    /// A loop or a comprehension over it.
    Iterated,
    /// `list()`, `tuple()`, `iter()`, `enumerate()`, `zip()`, `str.join()` of it.
    Copied,
    /// Formatted into text.
    Formatted,
    /// `set.pop()`.
    Picked,
    /// A generator expression over it.
    Generated,
    /// A directory listing (a catalog call listing a directory: `os.listdir`, `Path.glob`):
    /// its entries come in the file system's order.
    Listed,
    /// Sorted by a key that may give two elements the same key (`sorted(names,
    /// key=str.lower)`): the elements of a tie stay in the set's order.
    Sorted,
}

impl TakeKind {
    /// How a report says the order is taken.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Iterated => "iterating a set",
            Self::Copied => "copying a set into a sequence or text",
            Self::Formatted => "formatting a set",
            Self::Picked => "picking an element of a set",
            Self::Generated => "a generator expression over a set",
            Self::Listed => "listing a directory",
            Self::Sorted => "sorting a set",
        }
    }

    /// What the order taken is the order of, as a report names it.
    pub fn subject(self) -> &'static str {
        match self {
            Self::Listed => "a directory listing",
            _ => "a set of strings",
        }
    }

    /// Whose order the ties of a sort's key keep, as a report names it.
    pub fn owner(self) -> &'static str {
        match self {
            Self::Listed => "the listing's order",
            _ => "the set's order",
        }
    }

    /// Why the order changes, as a report states it.
    pub fn varies(self) -> &'static str {
        match self {
            Self::Listed => {
                "it differs between file systems and machines, as a directory lists its entries in the order the file system keeps them"
            }
            _ => "it changes between runs, as string hashes are randomized per process",
        }
    }
}

/// Where a flow ends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum OrderEnd {
    /// The function returns it.
    Return,
    /// The function returns it at this place of a tuple display (`return names, count`).
    ReturnItem(u8),
    /// The output call at `span` writes it in order (`symbol`: the catalog symbol, or the
    /// builtin exception class whose message it is).
    Output { span: Span, symbol: String },
    /// It is argument `param` of `callee` at the project call at `site`, carrying `handed` of
    /// the set's order.
    Arg {
        site: Span,
        callee: FuncKey,
        param: u8,
        handed: Handed,
    },
    /// It is stored at `span` in the attribute of an object of one of the project classes
    /// `attrs` names (`obj.attr = value`), or put in order into the container the attribute
    /// holds (`obj.attr.append(value)`, `obj.attr[key] = value`).
    Stored { span: Span, attrs: Vec<AttrRef> },
    /// The output call at `span` writes one element at a time as a progress line: the loop
    /// also works on the element (`print(f"removing {path}")` before `path.unlink()`). Not
    /// reported for an order taken in the same function, nor for a directory listing.
    Progress { span: Span, symbol: String },
}

/// How much of a set's order an argument of a project call carries ([`OrderEnd::Arg`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Handed {
    /// The whole value, in the set's order.
    Ordered,
    /// One element picked by the order: the callee writes it as it writes the whole value, but
    /// a raised message holding it names one element only.
    Picked,
    /// One element of the set at a time: the call runs once per element, so only an output
    /// that appends what each call writes, a stream, writes the set's order.
    Each,
}

/// Where a set's order a value has was taken: in `function`, at `at`, as `how` and `ties`
/// say ([`OrderTake`]), reached from the function holding the fact through the returning calls
/// `via` (none: taken by that function).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OrderOrigin {
    pub function: FuncKey,
    pub at: Place,
    pub how: TakeKind,
    pub ties: Option<String>,
    pub via: SharedChain,
}

// ----------------------------------------------------------------------------- local facts

/// A project call of the function: where it is, what it defines, and how it binds each
/// candidate's parameters.
pub(crate) struct OrderCall<'c> {
    pub at: (BlockId, usize),
    pub dst: VarId,
    pub span: Span,
    pub candidates: &'c [(FuncKey, Vec<(u8, VarId)>)],
    /// The receiver the candidates bind to their first parameter.
    pub recv: Option<VarId>,
}

/// What the summary of a function knows of it that its order flow reads.
pub(crate) struct LocalInput<'f, 'c> {
    pub f: &'f IrFunction,
    pub shape: &'c FnShape<'f>,
    pub cx: &'c TypeCtx<'f>,
    pub types: &'c FxHashMap<VarId, Val>,
    /// The types of its values with their arguments.
    pub inferred: &'c crate::infer::Inferred,
    pub callees: &'c FxHashMap<(BlockId, usize), Callee>,
    /// What its loads of a constant key of a builtin container read, built when asked.
    pub slots: &'c dyn Fn() -> Slots,
}

/// The kind of order a value carries in the flow: an element of the set (or a value computed
/// from one), or a whole value in the set's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Element,
    Ordered,
    /// One element picked from a value in a set's order (`items[0]`, `next(iter(items))`,
    /// `set.pop()`): which one it is depends on the order, so it reaches an output as the whole
    /// value does, but a raised message holding it names one element only.
    Picked,
}

/// A value of the flow with the kind of order it carries, the sort on the way whose key may tie
/// two elements (an index into [`LocalFlow::ties`]): a stable sort keeps a tie's elements in the
/// order it was handed, so the order flows on past it; and whether the value holds the entries
/// of one directory on this branch ([`LocalFlow::keeps_entries`]), whose names differ.
type Node = (VarId, Kind, Option<u32>, bool);

/// The builtins that end an order unless their key may give two elements the same key, with
/// the kind of order their result keeps then: `sorted` the whole value, `min` and `max` one
/// element.
const KEYED_BUILTINS: &[(&str, Kind)] = &[
    ("builtins.sorted", Kind::Ordered),
    ("builtins.min", Kind::Picked),
    ("builtins.max", Kind::Picked),
];

/// What one use of a value does with its order.
enum Step {
    To(VarId, Kind),
    /// Sorted or picked by a key that may tie two elements (the key as a report names it).
    Tie(VarId, Kind, String),
    /// The same object, read back under another name: it keeps the order it carries and the
    /// entries it holds.
    Same(VarId),
    End(OrderEnd),
}

/// The local order facts of `f` ([`SetOrderFacts::flows`]); `None` when no source reaches an
/// end.
pub(crate) fn local_facts(
    input: LocalInput<'_, '_>,
    calls: &[OrderCall<'_>],
) -> Option<Box<SetOrderFacts>> {
    let LocalInput {
        f,
        shape,
        cx,
        types,
        inferred,
        callees,
        slots,
    } = input;
    let budget = Budget::of_function("EFF112 order flow", f);
    let mut flow = LocalFlow {
        f,
        shape,
        cx,
        types,
        callees,
        calls: calls.iter().map(|c| (c.at, c)).collect(),
        inferred,
        sets: Closure::new(),
        elements: FxHashSet::default(),
        item_reads: std::cell::OnceCell::new(),
        results: calls.iter().map(|c| c.dst).collect(),
        places: std::cell::OnceCell::new(),
        slot_input: slots,
        slot_reads: std::cell::OnceCell::new(),
        keyed_stores: std::cell::OnceCell::new(),
        lengths: std::cell::OnceCell::new(),
        sorts: std::cell::OnceCell::new(),
        local_keys: std::cell::RefCell::default(),
        global_loads: std::cell::OnceCell::new(),
        ties: std::cell::RefCell::default(),
        work_calls: std::cell::OnceCell::new(),
        budget: &budget,
    };
    let mut sources: Vec<(OrderSource, VarId, Kind)> = Vec::new();
    flow.order_takes(&mut sources);
    flow.elements = sources
        .iter()
        .filter(|(_, _, kind)| *kind == Kind::Element)
        .map(|(_, v, _)| *v)
        .collect();
    for (i, p) in f.params.iter().enumerate().take(64) {
        sources.push((OrderSource::Param(i as u8), p.var, Kind::Ordered));
    }
    for bb in &f.blocks {
        for inst in &bb.insts {
            if let InstKind::AttrLoad { dst, obj, attr } = &inst.kind {
                let attrs = flow.attrs_of(*obj, attr);
                if !attrs.is_empty() {
                    let span = inst.span;
                    sources.push((OrderSource::Attr { span, attrs }, *dst, Kind::Ordered));
                }
            }
        }
    }
    for c in calls {
        let callees: Vec<FuncKey> = c.candidates.iter().map(|(k, _)| k.clone()).collect();
        let recv: Vec<String> = (c.recv.map(|r| flow.project_classes(r)))
            .unwrap_or_default()
            .into_iter()
            .cloned()
            .collect();
        // An item read at a place of the result is a flow of its own: it holds the order only
        // when a callee returns it as a whole (a pick) or at that place of a tuple.
        let items: Vec<(VarId, u8)> = (flow.places().reads.get(&c.dst).into_iter().flatten())
            .filter_map(|r| Some((r.dst, flow.result_item(r.obj, r.index, r.block)?)))
            .collect();
        let result = |item| OrderSource::Result {
            span: c.span,
            callees: callees.clone(),
            recv: recv.clone(),
            item,
        };
        sources.push((result(None), c.dst, Kind::Ordered));
        for (dst, item) in items {
            sources.push((result(Some(item)), dst, Kind::Picked));
        }
    }
    let mut ends_of: Vec<(OrderEnd, Option<u32>)> = Vec::new();
    let mut end_ids: FxHashMap<(OrderEnd, Option<u32>), usize> = FxHashMap::default();
    // The nodes a node passes its order on to, recorded where its own ends are found.
    let next_of: std::cell::RefCell<FxHashMap<Node, Vec<Node>>> = std::cell::RefCell::default();
    let closure: Closure<Node, KeySet<usize>> = Closure::new();
    let mut flows: Vec<OrderFlow> = Vec::new();
    for (source, v, kind) in sources {
        let reached = closure.ask(
            &budget,
            (v, kind, None, false),
            |node| {
                let (own, next) = flow.order_node(node, &mut ends_of, &mut end_ids);
                next_of.borrow_mut().insert(node, next);
                own
            },
            |node, out| out.extend(next_of.borrow_mut().remove(&node).into_iter().flatten()),
        );
        // Past the budget nothing is decided: the function keeps no facts (below).
        let reached = reached.open_means(std::rc::Rc::default());
        if reached.is_empty() {
            continue;
        }
        // An end reached without a tying sort is reached in the order taken, whatever else
        // reaches it.
        let direct: FxHashSet<&OrderEnd> = (reached.iter())
            .filter_map(|i| ends_of[*i].1.is_none().then_some(&ends_of[*i].0))
            .collect();
        let mut tied: BTreeMap<u32, Vec<OrderEnd>> = BTreeMap::new();
        let mut ends: Vec<OrderEnd> = Vec::new();
        for i in reached.iter() {
            let (end, tie) = &ends_of[*i];
            match tie {
                None => ends.push(end.clone()),
                Some(t) if !direct.contains(end) => tied.entry(*t).or_default().push(end.clone()),
                Some(_) => {}
            }
        }
        // An order taken here names the key whose ties keep it: the ends reached only past such
        // a sort get a flow of their own, from the take with that key. A parameter's, a call's
        // or an attribute's order was taken elsewhere: its ends stay together.
        let ties = flow.ties.borrow();
        match &source {
            OrderSource::Take(take) if take.ties.is_none() => {
                let mut seen: FxHashSet<OrderEnd> = FxHashSet::default();
                for (t, tied_ends) in tied {
                    let tied_ends: Vec<OrderEnd> = (tied_ends.into_iter())
                        .filter(|e| seen.insert(e.clone()))
                        .collect();
                    if !tied_ends.is_empty() {
                        let take = OrderTake {
                            ties: Some(ties.0[t as usize].clone()),
                            ..take.clone()
                        };
                        flows.push(OrderFlow {
                            source: OrderSource::Take(take),
                            ends: tied_ends,
                        });
                    }
                }
            }
            _ => {
                for end in tied.into_values().flatten() {
                    if !ends.contains(&end) {
                        ends.push(end);
                    }
                }
            }
        }
        if !ends.is_empty() {
            flows.push(OrderFlow { source, ends });
        }
    }
    // What the flows carry without the callees: a parameter's order, an attribute's.
    let own: Vec<Carried> = (flows.iter()).map(|f| Carried::own(&f.source)).collect();
    let (returns_attrs, stores_params) = attr_facts(&flows, &own);
    let facts = SetOrderFacts {
        flows,
        returns_attrs,
        stores_params,
        ..SetOrderFacts::default()
    };
    (!facts.is_empty() && !budget.spent()).then(|| Box::new(facts))
}

/// The tables one function's order flow reads.
struct LocalFlow<'f, 'c> {
    f: &'f IrFunction,
    shape: &'c FnShape<'f>,
    cx: &'c TypeCtx<'f>,
    types: &'c FxHashMap<VarId, Val>,
    callees: &'c FxHashMap<(BlockId, usize), Callee>,
    calls: FxHashMap<(BlockId, usize), &'c OrderCall<'c>>,
    /// The function's inferred types with their arguments.
    inferred: &'c crate::infer::Inferred,
    /// Whether a value is a set, and of text ([`Self::hashes_vary`]).
    sets: Closure<VarId, (bool, bool)>,
    /// The elements the function's loops over sets take.
    elements: FxHashSet<VarId>,
    /// Where the function reads an item, by the mapping's copy root and the key.
    item_reads: std::cell::OnceCell<ItemReads>,
    /// The results of the function's project calls.
    results: FxHashSet<VarId>,
    /// The function's reads at a constant place and the values it returns ([`Places`]).
    places: std::cell::OnceCell<Places>,
    /// What the function's loads of a constant key of a builtin container read ([`Slots`]).
    slot_input: &'c dyn Fn() -> Slots,
    /// The loads of a slot and the values stored there each reads, both ways, built when an
    /// order reaches such a store or such a load is sorted ([`Self::read_back`]).
    slot_reads: std::cell::OnceCell<SlotReads>,
    /// The copy roots of the containers the function stores an item into at a key that is no
    /// position ([`Self::keyed_by_stores`]).
    keyed_stores: std::cell::OnceCell<FxHashSet<VarId>>,
    /// The results of the function's `len()` calls, by the copy root of their argument.
    lengths: std::cell::OnceCell<FxHashMap<VarId, Vec<VarId>>>,
    /// The lists the function sorts in place (`items.sort()`): their copy roots, and the
    /// attributes read for one (`self.items.sort()`: the copy root of the object, the name).
    sorts: std::cell::OnceCell<Sorts>,
    /// A closure has a single definition known by its id, even for an unnamed lambda.
    local_keys: std::cell::RefCell<FxHashMap<heki_ir::FunctionId, KeyFacts>>,
    /// Starts of names read from the module, including those declared `global`.
    global_loads: std::cell::OnceCell<FxHashSet<u32>>,
    /// The keys of the sorts that may tie two elements, as reports name them ([`Node`]), and
    /// the index of each.
    ties: std::cell::RefCell<(Vec<String>, FxHashMap<String, u32>)>,
    /// The calls working on each loop element ([`LocalFlow::work_calls`]).
    work_calls: std::cell::OnceCell<WorkCalls>,
    budget: &'c Budget,
}

/// By a loop's element, the calls working on it, each with the copy root of its result.
type WorkCalls = FxHashMap<VarId, Vec<((BlockId, usize), VarId)>>;

/// What a path made of a path names: a path made from it (`pathlib.Path`), its text (`str`,
/// `os.fspath`), or it joined with more parts (`os.path.join`), the first argument.
pub(crate) const PATH_KEEPING: &[&str] = &[
    "pathlib.Path",
    "pathlib.PurePath",
    "pathlib.PosixPath",
    "pathlib.PurePosixPath",
    "os.path.join",
    "posixpath.join",
    "builtins.str",
    "os.fspath",
];

/// The loads reading a slot ([`Slots`]): by load, the copy roots of the values it may read, and
/// by stored value, the loads reading it.
#[derive(Default)]
struct SlotReads {
    stored: FxHashMap<VarId, Vec<VarId>>,
    loads: FxHashMap<VarId, Vec<VarId>>,
}

/// The lists a function sorts in place ([`LocalFlow::sorts`]).
#[derive(Default)]
struct Sorts {
    roots: FxHashSet<VarId>,
    attrs: FxHashSet<(VarId, String)>,
    /// The lists sorted in place by a key that may tie two elements, with the key: they keep
    /// the order of a tie's elements.
    tied: FxHashMap<VarId, String>,
    /// Those of them sorted by the name of an entry: no tie when the list holds the entries of
    /// one directory on the branch the flow came by.
    named: FxHashSet<VarId>,
}

/// A branch on a test of a length: its block, its condition, and its two sides.
type LengthBranch = (BlockId, VarId, BlockId, BlockId);

/// By the copy root of the value read, the reads of a function at a constant place
/// (`pair[1]`, and each target of an unpacking `a, b = pair`). And the copy roots of the values
/// it returns.
#[derive(Default)]
struct Places {
    reads: FxHashMap<VarId, Vec<PlaceRead>>,
    returned: FxHashSet<VarId>,
}

/// A read `dst = obj[index]` in `block` at the constant `place` (negative from the end).
#[derive(Clone, Copy)]
struct PlaceRead {
    block: BlockId,
    dst: VarId,
    obj: VarId,
    index: VarId,
    place: i64,
}

/// The places (block, instruction) of the item reads `obj[index]` of a function, by the copy
/// root of `obj` and `index`.
type ItemReads = FxHashMap<(VarId, VarId), Vec<(BlockId, usize)>>;

impl<'f, 'c> LocalFlow<'f, 'c> {
    fn inst_at(&self, at: (BlockId, usize)) -> &'f Inst {
        &self.f.block(at.0).insts[at.1]
    }

    /// The attributes `obj.attr` is: one for each project class the object may be an instance
    /// of. A guess at the object's classes keeps those that may have the attribute, as the
    /// typed attribute reads do.
    fn attrs_of(&self, obj: VarId, attr: &str) -> Vec<AttrRef> {
        let project = self.cx.project;
        let guessed = self.inferred.holds_guess(obj);
        (self.project_classes(obj).into_iter())
            .filter(|c| !guessed || project.may_have_attr(c, attr))
            .map(|class| AttrRef {
                class: class.clone(),
                attr: attr.to_owned(),
            })
            .collect()
    }

    /// The project classes `obj` may be an instance of.
    fn project_classes(&self, obj: VarId) -> Vec<&'c String> {
        let classes: &'c [String] = match self.types.get(&obj) {
            Some(Val::Inst(c, _)) => std::slice::from_ref(c),
            Some(Val::Union(cs)) => cs,
            _ => &[],
        };
        (classes.iter())
            .filter(|c| self.cx.project.is_project_class(c))
            .collect()
    }

    /// The end of a value put in order into the container `target` holds (its copy root), when
    /// an attribute read of a project class gives the container: what is put there is stored
    /// in the attribute, unless the function sorts the attribute's list in place.
    fn stored_into(&self, target: VarId, span: Span) -> Option<Step> {
        let (obj, attr) = self.attribute_read(target)?;
        let attrs = self.attrs_of(obj, attr);
        (!attrs.is_empty() && !self.attr_sorted_in_place(obj, attr))
            .then_some(Step::End(OrderEnd::Stored { span, attrs }))
    }

    /// The object and the name of the attribute read defining `v`.
    fn attribute_read(&self, v: VarId) -> Option<(VarId, &'f str)> {
        let heki_ir::walk::Def::Inst(b, i) = self.shape.def(v) else {
            return None;
        };
        match &self.f.block(b).insts[i as usize].kind {
            InstKind::AttrLoad { obj, attr, .. } => Some((*obj, attr.as_str())),
            _ => None,
        }
    }

    /// The lists the function sorts in place: the receivers of its `sort()` method calls that
    /// call no project method.
    fn sorts(&self) -> &Sorts {
        self.sorts.get_or_init(|| {
            let mut sorts = Sorts::default();
            for bb in &self.f.blocks {
                for (i, inst) in bb.insts.iter().enumerate() {
                    let InstKind::MethodCall {
                        recv,
                        method,
                        kwargs,
                        ..
                    } = &inst.kind
                    else {
                        continue;
                    };
                    if method != "sort"
                        || matches!(self.callees.get(&(bb.id, i)), Some(Callee::Project(..)))
                    {
                        continue;
                    }
                    let root = self.shape.copy_root(*recv);
                    // A list read back from a slot is the object stored there.
                    let mut lists = self.read_from_slot(root);
                    lists.push(root);
                    if let Some(ties) = self.key_ties(*recv, kwargs, false) {
                        let named = self.name_keyed(kwargs);
                        for list in lists {
                            if named {
                                sorts.named.insert(list);
                            }
                            sorts.tied.entry(list).or_insert_with(|| ties.clone());
                        }
                        continue;
                    }
                    sorts.roots.extend(lists);
                    if let Some((obj, attr)) = self.attribute_read(root) {
                        sorts
                            .attrs
                            .insert((self.shape.copy_root(obj), attr.to_owned()));
                    }
                }
            }
            sorts
        })
    }

    /// The copy roots of the values the load `v` may read back from a slot ([`Self::read_back`]).
    fn read_from_slot(&self, v: VarId) -> Vec<VarId> {
        if !matches!(
            self.shape.inst(v).map(|i| &i.kind),
            Some(InstKind::SubscriptLoad { .. } | InstKind::MethodCall { .. })
        ) {
            return Vec::new();
        }
        (self.slot_reads().stored.get(&v)).map_or_else(Vec::new, Vec::clone)
    }

    /// Whether the function sorts the list `v` is in place: it then holds no order, wherever
    /// it is written (a write before the sort is not told apart, a missed report).
    fn sorted_in_place(&self, v: VarId) -> bool {
        self.sorts().roots.contains(&self.shape.copy_root(v))
    }

    /// The key of a sort in place of the list `v` is in that may tie two elements, as an index
    /// into [`Self::ties`].
    fn tied_in_place(&self, v: VarId) -> Option<u32> {
        let key = self.sorts().tied.get(&self.shape.copy_root(v))?;
        Some(self.tie_id(key))
    }

    /// The index of `key` in [`Self::ties`].
    fn tie_id(&self, key: &str) -> u32 {
        let (keys, index) = &mut *self.ties.borrow_mut();
        *index.entry(key.to_owned()).or_insert_with(|| {
            keys.push(key.to_owned());
            u32::try_from(keys.len() - 1).unwrap_or(u32::MAX)
        })
    }

    /// The key of `sorted(arg, key=...)`, `min`, `max`, or `arg.sort(key=...)` as a report names
    /// it (`""`: a key heki does not name) when it may give two elements the same key, whose
    /// order a stable sort keeps (`key=str.lower` ties `Foo` and `foo`). `None` when the key
    /// tells every pair apart: no key, `key=None`, a function ([`Self::key_function`]) each of
    /// whose values is the element or a tuple holding it (`lambda n: (n.lower(), n)`,
    /// [`total_key`]), or for the items of a mapping (`d.items()`), its key (`lambda kv: kv[0]`,
    /// `operator.itemgetter(0)`), and for the entries of one directory (`list(path.iterdir())`,
    /// or `entries`: the flow came by a branch holding them, [`Node`]), their name.
    fn key_ties(
        &self,
        arg: VarId,
        kwargs: &[(Option<String>, VarId)],
        entries: bool,
    ) -> Option<String> {
        let (_, key) = kwargs.iter().find(|(n, _)| n.as_deref() == Some("key"))?;
        let root = self.shape.copy_root(*key);
        let items = matches!(
            self.shape.inst(self.shape.copy_root(arg)).map(|i| &i.kind),
            Some(InstKind::MethodCall { method, .. }) if method == "items"
        );
        let total = match self.shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::Const {
                literal: heki_ir::ConstLiteral::None,
                ..
            }) => true,
            Some(InstKind::Call { args, .. }) => {
                items
                    && matches!(self.shape.def(root), heki_ir::walk::Def::Inst(b, i)
                        if self.external_callee((b, i as usize)) == Some("operator.itemgetter"))
                    && matches!(args.as_slice(), [a] if self.shape.int_const(*a) == Some(0))
            }
            _ => {
                let facts = self.key_function(root);
                facts.elements || items && facts.items
            }
        };
        let total = total || self.name_key(root) && (entries || self.lists_one_directory(arg));
        (!total).then(|| self.key_shown(root).unwrap_or_default())
    }

    /// Whether the `key` keyword is the name of an entry ([`Self::name_key`]).
    fn name_keyed(&self, kwargs: &[(Option<String>, VarId)]) -> bool {
        (kwargs.iter()).any(|(n, key)| {
            n.as_deref() == Some("key") && self.name_key(self.shape.copy_root(*key))
        })
    }

    /// Whether the key `key` is the name of an entry: `lambda p: p.name`, a function returning it
    /// ([`Self::key_function`]), `operator.attrgetter("name")`.
    fn name_key(&self, key: VarId) -> bool {
        match self.shape.inst(key).map(|i| &i.kind) {
            Some(InstKind::Call { args, .. }) => {
                matches!(self.shape.def(key), heki_ir::walk::Def::Inst(b, i)
                    if self.external_callee((b, i as usize)) == Some("operator.attrgetter"))
                    && matches!(args.as_slice(), [a] if self.shape.str_const(*a) == Some("name"))
            }
            _ => self.key_function(key).entries,
        }
    }

    /// Which inputs a function used as this key tells apart. A closure has one known body.
    /// For a module function every definition must distinguish the inputs, since either arm of
    /// a platform test may bind it. An external body belongs to a different file.
    fn key_function(&self, key: VarId) -> KeyFacts {
        if let Some(InstKind::MakeClosure {
            func_id: Some(id), ..
        }) = self.shape.inst(key).map(|i| &i.kind)
        {
            return *self.local_keys.borrow_mut().entry(*id).or_insert_with(|| {
                let g = self.cx.ir().function(*id);
                let keeps = g.decorators.iter().enumerate().all(|(i, d)| {
                    g.decorator_spans
                        .get(i)
                        .and_then(|span| self.key_decorator(d, span))
                        .and_then(|symbol| crate::decorators::resolved_entry(d, &symbol))
                        .is_some_and(|entry| entry.keeps_call)
                });
                KeyFacts::of(g, keeps)
            });
        }
        let value = self.types.get(&key);
        let callee = self.cx.resolve_call(value);
        if let Callee::Project(keys, false) = &callee
            && let [function] = keys.as_slice()
            && function.module == self.cx.module.module_name
            && self.cx.call_targets_complete(value, &callee)
        {
            return self.cx.sort_keys.facts(self.cx, &function.qualname);
        }
        KeyFacts::default()
    }

    /// A `global` declaration in the creating function or an enclosing one makes the
    /// decorator's first name a global load even when a factory binds the same name.
    fn key_decorator(&self, text: &str, span: &Span) -> Option<String> {
        // Module imports are SSA locals in the module body, even when the decorator
        // has no LoadGlobal instruction. Resolve them in the module's own bindings.
        if self.f.is_module_body {
            return self.cx.module.module_decorator(text);
        }
        let globals = self.global_loads.get_or_init(|| {
            self.f
                .blocks
                .iter()
                .flat_map(|b| &b.insts)
                .filter(|i| matches!(i.kind, InstKind::LoadGlobal { .. }))
                .map(|i| i.span.start)
                .collect()
        });
        if globals.contains(&span.start) {
            return self.cx.module.module_decorator(text);
        }
        self.cx.nested_decorator_symbol(
            text,
            self.f,
            &mut self.cx.sort_keys.scopes.borrow_mut(),
            self.budget,
        )
    }

    /// Whether `v` holds the entries of one directory, whose names differ: a listing of a
    /// directory's own entries (`path.iterdir()`, `os.scandir(path)`, `path.glob("*.json")`
    /// with a pattern of one level), or a list copied from one.
    fn lists_one_directory(&self, v: VarId) -> bool {
        let root = self.shape.copy_root(v);
        let heki_ir::walk::Def::Inst(b, i) = self.shape.def(root) else {
            return false;
        };
        let symbol = self.external_callee((b, i as usize));
        match &self.f.block(b).insts[i as usize].kind {
            InstKind::Call { args, .. } if symbol == Some("builtins.list") => {
                matches!(args.as_slice(), [a] if self.shape.copy_root(*a) != root
                    && self.lists_one_directory_call(*a))
            }
            _ => self.lists_one_directory_call(root),
        }
    }

    /// Whether the call defining `v` lists the entries of one directory ([`Self::lists_one_directory`]).
    fn lists_one_directory_call(&self, v: VarId) -> bool {
        let heki_ir::walk::Def::Inst(b, i) = self.shape.def(self.shape.copy_root(v)) else {
            return false;
        };
        match self.external_callee((b, i as usize)) {
            Some("pathlib.Path.iterdir" | "os.scandir") => true,
            Some("pathlib.Path.glob") => matches!(&self.f.block(b).insts[i as usize].kind,
                InstKind::MethodCall { args, .. } if matches!(args.as_slice(),
                    [a] if self.shape.str_const(*a).is_some_and(|t| !t.contains('/') && !t.contains("**")))),
            _ => false,
        }
    }

    /// A key as a report names it: a name, an attribute of one (`str.lower`), or a call with
    /// constant arguments (`attrgetter("name")`).
    fn key_shown(&self, v: VarId) -> Option<String> {
        // The attributes read on the way down to the name, outermost first (at most four).
        let mut attrs: Vec<&str> = Vec::new();
        let mut at = v;
        let base = loop {
            match &self.shape.inst(self.shape.copy_root(at))?.kind {
                InstKind::AttrLoad { obj, attr, .. } if attrs.len() < 4 => {
                    attrs.push(attr);
                    at = *obj;
                }
                InstKind::LoadGlobal { name, .. }
                | InstKind::LoadName { name, .. }
                | InstKind::LoadDeref { name, .. }
                | InstKind::LoadCell { name, .. } => break name.clone(),
                InstKind::Call {
                    callee,
                    args,
                    kwargs,
                    ..
                } if kwargs.is_empty() => {
                    let shown = (args.iter())
                        .map(|a| {
                            (self.shape.str_const(*a).map(|s| format!("{s:?}")))
                                .or_else(|| self.shape.int_const(*a).map(|n| n.to_string()))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    break format!("{callee}({})", shown.join(", "));
                }
                _ => return None,
            }
        };
        Some(
            attrs
                .iter()
                .rev()
                .fold(base, |shown, a| format!("{shown}.{a}")),
        )
    }

    /// Whether the function sorts the list it keeps in `obj.attr` in place
    /// (`self.items.sort()`).
    fn attr_sorted_in_place(&self, obj: VarId, attr: &str) -> bool {
        (self.sorts().attrs).contains(&(self.shape.copy_root(obj), attr.to_owned()))
    }

    /// The function's reads at a constant place and the values it returns ([`Places`]).
    fn places(&self) -> &Places {
        self.places.get_or_init(|| {
            let mut places = Places::default();
            for bb in &self.f.blocks {
                for inst in &bb.insts {
                    if let InstKind::SubscriptLoad {
                        dst,
                        obj,
                        index,
                        key_const: None,
                        is_slice: false,
                        ..
                    } = &inst.kind
                        && let Some(place) = self.shape.int_const(*index)
                    {
                        let read = PlaceRead {
                            block: bb.id,
                            dst: *dst,
                            obj: *obj,
                            index: *index,
                            place,
                        };
                        let root = self.shape.copy_root(*obj);
                        places.reads.entry(root).or_default().push(read);
                    }
                }
                if let Terminator::Return(Some(r)) = bb.terminator {
                    places.returned.insert(self.shape.copy_root(r));
                }
            }
            places
        })
    }

    /// The items of the tuple display `v` is a copy of, when none is unpacked (`*rest`) and
    /// [`SetOrderFacts::returns_places`] can name each place: a record, whose items keep their
    /// places.
    fn record(&self, v: VarId) -> Option<&'f [VarId]> {
        match &self.shape.inst(self.shape.copy_root(v))?.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple,
                elems,
                ..
            } if elems.len() <= 64 && !elems.iter().any(|&e| self.f.is_unpacked(e)) => Some(elems),
            _ => None,
        }
    }

    /// The place at which `obj[index]` in `block` takes an item of a project call's result,
    /// when it is a pick from a value in order ([`Self::order_uses`]): it is a flow of its own,
    /// whose item a callee returning a tuple may hold no order in. A result the function sorts
    /// in place is a list, never a tuple display: the flow of the whole result reads its items,
    /// as it reads the sort ([`Self::sorted_in_place`], [`Self::tied_in_place`]).
    fn result_item(&self, obj: VarId, index: VarId, block: BlockId) -> Option<u8> {
        let place = u8::try_from(self.shape.int_const(index)?).ok()?;
        let root = self.shape.copy_root(obj);
        (place < 64
            && self.results.contains(&root)
            && !self.sorts().roots.contains(&root)
            && !self.sorts().tied.contains_key(&root)
            && !self.looked_up(obj, index)
            && !self.bounded_to_one(obj, block)
            && !self.keyed_attribute_read(obj, index))
        .then_some(place)
    }

    /// Whether `obj[index]` reads the container of an attribute at a computed key that is not
    /// a number: a lookup by key ([`Self::order_uses`]).
    fn keyed_attribute_read(&self, obj: VarId, index: VarId) -> bool {
        let number = self.shape.int_const(index).is_some()
            || self
                .inferred_ty(index)
                .is_some_and(|t| matches!(&t, Ty::Inst(o) if o.class == "builtins.int"));
        !number && self.attribute_read(self.shape.copy_root(obj)).is_some()
    }

    /// The external function the call defining `v` calls.
    fn external_defining(&self, v: VarId) -> Option<&'c str> {
        match self.shape.def(v) {
            heki_ir::walk::Def::Inst(b, i) => self.external_callee((b, i as usize)),
            _ => None,
        }
    }

    fn external_callee(&self, at: (BlockId, usize)) -> Option<&'c str> {
        match self.callees.get(&at) {
            Some(Callee::External(symbol)) => Some(symbol),
            _ => None,
        }
    }

    /// The orders the function takes, each with the value carrying it.
    fn order_takes(&self, out: &mut Vec<(OrderSource, VarId, Kind)>) {
        let f = self.f;
        let mut next_of: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
        for bb in &f.blocks {
            for inst in &bb.insts {
                if let InstKind::IterNext { dst, iter, .. } = &inst.kind {
                    next_of.entry(*iter).or_default().push(*dst);
                }
            }
        }
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let at = (bb.id, i);
                let take = |how| OrderTake {
                    span: inst.span,
                    how,
                    ties: None,
                };
                match &inst.kind {
                    // The iterable a comprehension or a generator expression of its own is
                    // handed (`.0`) is taken where it is created.
                    InstKind::MakeIter { dst, iterable, .. }
                        if f.var_name(*iterable) != Some(".0")
                            && self.order_taken(*iterable, bb.id) =>
                    {
                        for e in next_of.get(dst).into_iter().flatten() {
                            out.push((
                                OrderSource::Take(take(TakeKind::Iterated)),
                                *e,
                                Kind::Element,
                            ));
                        }
                    }
                    InstKind::MakeGenExpr {
                        dst, outer_iter, ..
                    } if self.order_taken(*outer_iter, bb.id) => out.push((
                        OrderSource::Take(take(TakeKind::Generated)),
                        *dst,
                        Kind::Ordered,
                    )),
                    InstKind::Format { dst, value, .. } | InstKind::Convert { dst, value, .. }
                        if self.order_taken(*value, bb.id) =>
                    {
                        out.push((
                            OrderSource::Take(take(TakeKind::Formatted)),
                            *dst,
                            Kind::Ordered,
                        ));
                    }
                    InstKind::MethodCall {
                        dst, recv, method, ..
                    } if method == "pop" && self.order_taken(*recv, bb.id) => out.push((
                        OrderSource::Take(take(TakeKind::Picked)),
                        *dst,
                        Kind::Picked,
                    )),
                    InstKind::MethodCall {
                        dst, method, args, ..
                    } if method == "join"
                        && args.first().is_some_and(|a| self.order_taken(*a, bb.id)) =>
                    {
                        out.push((
                            OrderSource::Take(take(TakeKind::Copied)),
                            *dst,
                            Kind::Ordered,
                        ));
                    }
                    // A list or dict comprehension before Python 3.12 is a function of its own
                    // the creating function hands the iterated set to (`__comp_<id>`).
                    InstKind::Call {
                        dst,
                        callee,
                        callee_var: None,
                        args,
                        ..
                    } if self.ordered_comprehension(callee)
                        && args.first().is_some_and(|a| self.order_taken(*a, bb.id)) =>
                    {
                        out.push((
                            OrderSource::Take(take(TakeKind::Iterated)),
                            *dst,
                            Kind::Ordered,
                        ));
                    }
                    // A directory listing comes in the order the file system keeps its entries.
                    InstKind::Call { dst, args, .. } | InstKind::MethodCall { dst, args, .. }
                        if self
                            .external_callee(at)
                            .is_some_and(|s| self.lists_directory(s))
                            && !self.lists_procfs(&inst.kind, args) =>
                    {
                        out.push((
                            OrderSource::Take(take(TakeKind::Listed)),
                            *dst,
                            Kind::Ordered,
                        ));
                    }
                    InstKind::Call { dst, args, .. }
                        if self
                            .external_callee(at)
                            .is_some_and(|s| KEEPING_BUILTINS.contains(&s))
                            && args.first().is_some_and(|a| self.order_taken(*a, bb.id)) =>
                    {
                        let how = match self.external_callee(at) {
                            Some(
                                "builtins.iter" | "builtins.next" | "builtins.enumerate"
                                | "builtins.zip" | "builtins.reversed",
                            ) => TakeKind::Iterated,
                            _ => TakeKind::Copied,
                        };
                        out.push((OrderSource::Take(take(how)), *dst, Kind::Ordered));
                    }
                    // A set sorted, or an element picked, by a key that may tie two elements:
                    // the ties keep the set's order.
                    InstKind::Call {
                        dst, args, kwargs, ..
                    } => {
                        let keyed = (self.external_callee(at))
                            .and_then(|s| KEYED_BUILTINS.iter().find(|(k, _)| *k == s));
                        if let Some((symbol, kind)) = keyed
                            && let [arg] = args.as_slice()
                            && self.order_taken(*arg, bb.id)
                            && let Some(ties) = self.key_ties(*arg, kwargs, false)
                        {
                            let how = match *symbol {
                                "builtins.sorted" => TakeKind::Sorted,
                                _ => TakeKind::Picked,
                            };
                            let take = OrderTake {
                                ties: Some(ties),
                                ..take(how)
                            };
                            out.push((OrderSource::Take(take), *dst, *kind));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether a listing call `kind`, with the arguments `args`, lists `/proc` or a directory
    /// below it (`os.listdir("/proc")`, `Path("/proc").iterdir()`): procfs lists its entries
    /// (process ids) in a fixed order, not in the order a file system keeps. The directory is the
    /// path whose method is called, or the first argument (also of `os.listdir`, a method of the
    /// module).
    fn lists_procfs(&self, kind: &InstKind, args: &[VarId]) -> bool {
        if let InstKind::MethodCall { recv, .. } = kind
            && self.procfs_path(*recv)
        {
            return true;
        }
        args.first().is_some_and(|a| self.procfs_path(*a))
    }

    /// Whether `v` is the text `/proc` or a path below it, or a path made of one by a call
    /// keeping it ([`PATH_KEEPING`]) or by `/` (`Path("/proc")`, `Path("/proc") / pid`,
    /// `os.path.join("/proc", pid)`). An absolute part joined to it names a path of its own
    /// (`os.path.join("/proc", "/etc")`).
    fn procfs_path(&self, v: VarId) -> bool {
        let absolute = |x: &VarId| {
            (self.shape.str_const(self.shape.copy_root(*x))).is_some_and(|t| t.starts_with('/'))
        };
        let mut at = v;
        loop {
            let root = self.shape.copy_root(at);
            if (self.shape.str_const(root)).is_some_and(|t| t == "/proc" || t.starts_with("/proc/"))
            {
                return true;
            }
            at = match self.shape.inst(root).map(|i| &i.kind) {
                Some(InstKind::Call { args, .. } | InstKind::MethodCall { args, .. })
                    if matches!(self.shape.def(root), heki_ir::walk::Def::Inst(b, i)
                        if self.external_callee((b, i as usize)).is_some_and(|s| PATH_KEEPING.contains(&s))) =>
                {
                    match args.split_first() {
                        Some((a, rest)) if !rest.iter().any(absolute) => *a,
                        _ => return false,
                    }
                }
                Some(InstKind::BinOp {
                    op: BinOpKind::Div,
                    lhs,
                    rhs,
                    ..
                }) if !absolute(rhs) => *lhs,
                _ => return false,
            };
        }
    }

    /// Whether the output at `at` writing `v`, one element at a time, is a progress line: `v`
    /// is made of a loop's element (`print(f"removing {path}")`) and the loop also hands that
    /// element to a call working on it (`path.unlink()`, `convert(path)`), a call that is not
    /// an output, not a builtin but `open`, whose result is neither part of what is written
    /// nor only tested (`if path.is_file():` filters). A loop that only filters and prints is a
    /// listing, not a progress line.
    fn progress_line(&self, v: VarId, at: (BlockId, usize)) -> bool {
        // What the written value is made of, a few steps back.
        let mut made_of: Vec<VarId> = vec![v];
        let mut i = 0;
        while i < made_of.len() && made_of.len() < 24 {
            let x = made_of[i];
            i += 1;
            let parts: Vec<VarId> = match self.shape.inst(x).map(|i| &i.kind) {
                Some(InstKind::Copy { src, .. }) => vec![*src],
                Some(InstKind::Format { value, .. } | InstKind::Convert { value, .. }) => {
                    vec![*value]
                }
                Some(InstKind::BuildString { parts, .. }) => parts.clone(),
                Some(InstKind::BinOp { lhs, rhs, .. }) => vec![*lhs, *rhs],
                Some(InstKind::AttrLoad { obj, .. }) => vec![*obj],
                Some(InstKind::SubscriptLoad { obj, .. }) => vec![*obj],
                Some(InstKind::MethodCall { recv, args, .. }) => {
                    std::iter::once(*recv).chain(args.iter().copied()).collect()
                }
                Some(InstKind::Call { args, .. }) => args.clone(),
                _ => Vec::new(),
            };
            for part in parts {
                if !made_of.contains(&part) {
                    made_of.push(part);
                }
            }
        }
        let roots: Vec<VarId> = made_of.iter().map(|x| self.shape.copy_root(*x)).collect();
        let mut elements = (roots.iter()).filter(|x| {
            matches!(
                self.shape.inst(**x).map(|i| &i.kind),
                Some(InstKind::IterNext { .. })
            )
        });
        // A call other than this output whose result is not written. Each call's result is its
        // own value, so at most one call per written value is passed over.
        let work = self.work_calls();
        elements.any(|e| {
            (work.get(e)).is_some_and(|calls| {
                (calls.iter()).any(|(site, result)| *site != at && !roots.contains(result))
            })
        })
    }

    /// By a loop's element, the calls working on it or on what is read from it (`entry.path`)
    /// ([`Self::works`]), each with the copy root of its result: found once per function.
    fn work_calls(&self) -> &WorkCalls {
        self.work_calls.get_or_init(|| {
            let element = |x: VarId| {
                let root = self.shape.copy_root(x);
                matches!(
                    self.shape.inst(root).map(|i| &i.kind),
                    Some(InstKind::IterNext { .. })
                )
                .then_some(root)
            };
            let mut read_from: FxHashMap<VarId, VarId> = FxHashMap::default();
            for bb in &self.f.blocks {
                for inst in &bb.insts {
                    if let InstKind::AttrLoad { dst, obj, .. } = &inst.kind
                        && let Some(e) = element(*obj)
                    {
                        read_from.insert(*dst, e);
                    }
                }
            }
            let held = |x: &VarId| {
                element(*x).or_else(|| read_from.get(&self.shape.copy_root(*x)).copied())
            };
            let mut work = WorkCalls::default();
            for bb in &self.f.blocks {
                for (i, inst) in bb.insts.iter().enumerate() {
                    let (dst, method, operands): (_, _, Vec<VarId>) = match &inst.kind {
                        InstKind::Call { dst, args, .. } => {
                            (*dst, None, args.iter().filter_map(held).collect())
                        }
                        InstKind::MethodCall {
                            dst,
                            recv,
                            method,
                            args,
                            ..
                        } => (
                            *dst,
                            Some(method.as_str()),
                            std::iter::once(recv).chain(args).filter_map(held).collect(),
                        ),
                        _ => continue,
                    };
                    if operands.is_empty() || !self.works((bb.id, i), dst, method) {
                        continue;
                    }
                    // An element handed twice is listed twice: no answer changes.
                    for e in operands {
                        let call = ((bb.id, i), self.shape.copy_root(dst));
                        work.entry(e).or_default().push(call);
                    }
                }
            }
            work
        })
    }

    /// Whether the call at `at`, with the result `dst` (`method`: of a method call), works on
    /// what it is handed ([`Self::progress_line`]).
    fn works(&self, at: (BlockId, usize), dst: VarId, method: Option<&str>) -> bool {
        if method.is_some_and(|m| self.keeping_method(at, m)) {
            return false;
        }
        if let Some(Callee::External(symbol)) = self.callees.get(&at) {
            let builtin = symbol.starts_with("builtins.") && symbol != "builtins.open";
            let output = appends(symbol)
                || symbol.starts_with("logging.")
                || symbol.starts_with("warnings.")
                || (self.cx.catalog(symbol)).is_some_and(|e| e.writes_in_order.is_some());
            if builtin || output {
                return false;
            }
        }
        // A result only tested filters the loop (`if path.is_file():`, also as an operand of
        // `and` / `or` or under `not`).
        !self.only_tested(dst, 3)
    }

    /// Whether `v` is only tested: every reader branches on it, negates it, or joins it into a
    /// value (`a and b`) only tested in turn, `depth` joins deep.
    fn only_tested(&self, v: VarId, depth: u8) -> bool {
        // The values joined so far, one level of joins per round; a local holding one
        // (`keep = p.is_file()`) is the value again, in the same round.
        let mut level = vec![v];
        for round in 0..=depth {
            let mut joined = Vec::new();
            let mut k = 0;
            while let Some(&v) = level.get(k) {
                k += 1;
                let readers = self.shape.readers(v);
                if readers.is_empty() {
                    return false;
                }
                for u in readers {
                    match *u {
                        Use::Terminator(b) => {
                            if !matches!(
                                self.f.block(b).terminator,
                                Terminator::Branch { cond, .. } if cond == v
                            ) {
                                return false;
                            }
                        }
                        Use::Inst(b, i) => match &self.f.block(b).insts[i as usize].kind {
                            InstKind::UnaryOp { dst, .. } if round < depth => joined.push(*dst),
                            InstKind::Copy { dst, .. } => level.push(*dst),
                            _ => return false,
                        },
                        Use::Phi(b, i) => {
                            if round == depth {
                                return false;
                            }
                            joined.push(self.f.block(b).phis[i as usize].dst);
                        }
                    }
                }
            }
            level = joined;
        }
        true
    }

    /// Whether the method call at `at` to `method` is one of [`KEEPING_METHODS`] of text or a
    /// container: decided by its callee where heki resolves one (`builtins.str.replace`, a
    /// method of a `collections` or `typing` class), so a method of the same name of another
    /// class (`pathlib.Path.replace`, a file move) or of a project class is a call like any
    /// other; by the name alone for a receiver heki cannot type.
    fn keeping_method(&self, at: (BlockId, usize), method: &str) -> bool {
        if !KEEPING_METHODS.contains(&method) {
            return false;
        }
        match self.callees.get(&at) {
            Some(Callee::External(symbol)) => (symbol.strip_suffix(method))
                .and_then(|owner| owner.strip_suffix('.'))
                .is_some_and(|owner| {
                    ["builtins.", "collections.", "typing."]
                        .iter()
                        .any(|m| owner.starts_with(m))
                }),
            Some(Callee::Project(..)) => false,
            _ => true,
        }
    }

    /// Whether the catalog call `symbol` lists a directory (`path_access` with the `list`
    /// operation).
    fn lists_directory(&self, symbol: &str) -> bool {
        (self.cx.catalog(symbol))
            .and_then(|e| e.path_access.as_deref())
            .is_some_and(|a| a.op == heki_kb::PathOp::List)
    }

    /// Whether `callee` names a list or dict comprehension lowered as a function of its own,
    /// whose result keeps the order of what it iterates.
    fn ordered_comprehension(&self, callee: &str) -> bool {
        matches!(
            self.comprehension(callee),
            Some("<listcomp>" | "<dictcomp>")
        )
    }

    /// Whether `callee` names a dict comprehension lowered as a function of its own.
    fn dict_comprehension(&self, callee: &str) -> bool {
        self.comprehension(callee) == Some("<dictcomp>")
    }

    /// The name of the comprehension `callee` names when it is lowered as a function of its
    /// own (`__comp_<id>`, before Python 3.12).
    fn comprehension(&self, callee: &str) -> Option<&'f str> {
        let id = callee.strip_prefix("__comp_")?.parse::<u32>().ok()?;
        Some(self.cx.ir().function(heki_ir::FunctionId(id)).name.as_str())
    }

    /// Whether a use in block `at` takes the order of `v`: a set of run-dependent hashes that
    /// may hold two elements there.
    fn order_taken(&self, v: VarId, at: BlockId) -> bool {
        self.hashes_vary(v) && !self.bounded_to_one(v, at)
    }

    /// Whether `v` is a set whose elements' hashes change between runs: a set (`SET`) of text
    /// (`TEXT`), each part decided where the value is made or joined from the values it is
    /// made of ([`Self::set_sources`]).
    fn hashes_vary(&self, v: VarId) -> bool {
        let (set, text) = self.set_and_text(v);
        set && text
    }

    /// Whether `v` is a set, of any elements.
    fn is_set(&self, v: VarId) -> bool {
        self.set_and_text(v).0
    }

    fn set_and_text(&self, v: VarId) -> (bool, bool) {
        *self
            .sets
            .ask(
                self.budget,
                v,
                |x| self.set_own(x),
                |x, out| self.set_sources(x, out),
            )
            .open_means(std::rc::Rc::default())
    }

    /// Whether `v` itself is a set, and whether its elements are text, as where it is made says:
    /// a display, `set()` / `frozenset()` of text, a set operator, a module constant bound once to
    /// a set of text, a mapping's keys, or its inferred type.
    fn set_own(&self, v: VarId) -> (bool, bool) {
        let Some((_, inst)) = self.shape.defining(v) else {
            return self.typed_set(v);
        };
        match &inst.kind {
            InstKind::Copy { .. } => (false, false),
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Set,
                dst,
                elems,
            } => (true, self.all_text(elems) || self.filled_with_text(*dst)),
            // A set operator makes a set of a set (its operands' facts, joined in) or of a
            // mapping's view; `|` of two mappings makes a mapping.
            InstKind::BinOp {
                op: BinOpKind::BitAnd | BinOpKind::BitOr | BinOpKind::BitXor | BinOpKind::Sub,
                in_place: false,
                lhs,
                rhs,
                ..
            } => (self.is_view(*lhs) || self.is_view(*rhs), false),
            InstKind::Call { args, .. } => match self.external_defining(v) {
                Some("builtins.set" | "builtins.frozenset") => {
                    (true, args.first().is_some_and(|a| self.text_items(*a)))
                }
                _ => self.typed_set(v),
            },
            InstKind::MethodCall { recv, method, .. } if method == "keys" => {
                (false, self.text_keys(*recv))
            }
            _ => self.typed_set(v),
        }
    }

    /// Whether `v` is a view of a mapping's keys or items, which set operators take as a set.
    fn is_view(&self, v: VarId) -> bool {
        matches!(
            self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
            Some(InstKind::MethodCall { method, .. }) if method == "keys" || method == "items"
        )
    }

    /// The values whose set and text `v` takes on: a copy's source, a phi's inputs, a set
    /// operator's operands, the argument of `set()` / `frozenset()`.
    fn set_sources(&self, v: VarId, out: &mut Vec<VarId>) {
        match self.shape.def(v) {
            heki_ir::walk::Def::Phi(b, i) => out.extend(
                self.f.block(b).phis[i as usize]
                    .incoming
                    .iter()
                    .map(|(_, x)| *x),
            ),
            heki_ir::walk::Def::Inst(b, i) => match &self.inst_at((b, i as usize)).kind {
                InstKind::Copy { src, .. } => out.push(*src),
                InstKind::BinOp {
                    op: BinOpKind::BitAnd | BinOpKind::BitOr | BinOpKind::BitXor | BinOpKind::Sub,
                    lhs,
                    rhs,
                    in_place: false,
                    ..
                } => out.extend([*lhs, *rhs]),
                InstKind::Call { args, .. }
                    if matches!(
                        self.external_callee((b, i as usize)),
                        Some("builtins.set" | "builtins.frozenset")
                    ) =>
                {
                    out.extend(args.first().copied());
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Every value of `elems`, at least one, is text.
    fn all_text(&self, elems: &[VarId]) -> bool {
        !elems.is_empty() && elems.iter().all(|e| self.holds_text(*e))
    }

    /// `v` is a `str` or `bytes` value.
    fn holds_text(&self, v: VarId) -> bool {
        matches!(
            self.types.get(&v),
            Some(Val::Inst(c, _)) if c == "builtins.str" || c == "builtins.bytes"
        )
    }

    /// The set `set_var` (an empty display) is filled with text: each `add` on it or on a copy
    /// of it, at least one, adds text.
    fn filled_with_text(&self, set_var: VarId) -> bool {
        let mut added = false;
        let found_other = reach(
            self.budget,
            [set_var],
            |x, next| {
                for u in self.shape.readers(x) {
                    if let Use::Inst(b, i) = *u
                        && let InstKind::Copy { dst, .. } = &self.inst_at((b, i as usize)).kind
                    {
                        next.push(*dst);
                    }
                }
            },
            |x| {
                for u in self.shape.readers(x) {
                    let Use::Inst(b, i) = *u else {
                        continue;
                    };
                    if let InstKind::MethodCall {
                        recv, method, args, ..
                    } = &self.inst_at((b, i as usize)).kind
                        && *recv == x
                        && method == "add"
                    {
                        if !args.first().is_some_and(|a| self.holds_text(*a)) {
                            return Visit::Stop(());
                        }
                        added = true;
                    }
                }
                Visit::Expand
            },
        );
        added && found_other == Answer::Known(None)
    }

    /// The items of iterable `v` are text: a display of text, or a value whose inferred items
    /// are.
    fn text_items(&self, v: VarId) -> bool {
        let root = self.shape.copy_root(v);
        match self.shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::AllocBuiltin { elems, .. }) if self.all_text(elems) => true,
            _ => self.inferred_ty(root).is_some_and(|t| items_are_text(&t)),
        }
    }

    /// What `v`'s inferred type says: a set or frozenset, and of text.
    fn typed_set(&self, v: VarId) -> (bool, bool) {
        self.inferred_ty(v).map_or((false, false), |t| {
            let set = matches!(&t, Ty::Inst(o) if o.class == "builtins.set" || o.class == "builtins.frozenset");
            (set, items_are_text(&t))
        })
    }

    /// Whether `obj[index]` looks an item up by key: `obj` is a mapping, or the key is text.
    fn looked_up(&self, obj: VarId, index: VarId) -> bool {
        self.is_mapping(obj) || self.keyed_by_stores(obj) || self.text_key(index)
    }

    /// Whether the inferred type of `index` is text, which no sequence takes as a position.
    fn text_key(&self, index: VarId) -> bool {
        self.inferred_ty(index).is_some_and(
            |t| matches!(&t, Ty::Inst(o) if o.class == "builtins.str" || o.class == "builtins.bytes"),
        )
    }

    /// Whether `v` is the element of a loop over a directory listing (`for gl in glob.iglob(p)`):
    /// a name, a path or an entry, never a position.
    fn listed_entry(&self, v: VarId) -> bool {
        matches!(self.shape.inst(self.shape.copy_root(v)).map(|i| &i.kind),
            Some(InstKind::IterNext { iter, .. })
                if matches!(self.shape.inst(self.shape.copy_root(*iter)).map(|i| &i.kind),
                    Some(InstKind::MakeIter { iterable, .. })
                        if self.external_defining(self.shape.copy_root(*iterable))
                            .is_some_and(|s| self.lists_directory(s))))
    }

    /// Whether the function stores an item into the container `v` is in at a key that is no
    /// position, which makes it a mapping: a text constant, text, or an element taken from a set
    /// or a listing (text, tuples of it, paths, entries). Items read from it are looked up by
    /// key, whatever order the keys went in (`pre[entry] = 1` for each listed entry, then
    /// `pre[name]`); its order goes on through what iterates or lists it.
    fn keyed_by_stores(&self, v: VarId) -> bool {
        let keyed = self.keyed_stores.get_or_init(|| {
            let mut keyed = FxHashSet::default();
            for bb in &self.f.blocks {
                for inst in &bb.insts {
                    if let InstKind::SubscriptStore { obj, index, .. } = &inst.kind
                        && (self.shape.str_const(*index).is_some()
                            || self.text_key(*index)
                            || self.elements.contains(&self.shape.copy_root(*index))
                            || self.listed_entry(*index))
                    {
                        keyed.insert(self.shape.copy_root(*obj));
                    }
                }
            }
            keyed
        });
        keyed.contains(&self.shape.copy_root(v))
    }

    /// Whether `v` is a mapping: a dict display or comprehension, a mapping class called, or
    /// a value of an inferred mapping type.
    fn is_mapping(&self, v: VarId) -> bool {
        let root = self.shape.copy_root(v);
        match self.shape.inst(root).map(|i| &i.kind) {
            Some(
                InstKind::DictLiteral { .. }
                | InstKind::AllocBuiltin {
                    kind: BuiltinKind::Dict,
                    ..
                },
            ) => true,
            Some(InstKind::Call { callee, .. }) if self.dict_comprehension(callee) => true,
            _ => {
                self.external_defining(root).is_some_and(|s| MAPPINGS.contains(&s))
                    || self.inferred_ty(root).is_some_and(|t| {
                        matches!(&t, Ty::Inst(o) if matches!(o.args, Args::Map(..)) || MAPPINGS.contains(&o.class.as_str()))
                    })
            }
        }
    }

    /// Whether `method` called on `recv` puts its arguments into a container that keeps their
    /// order. A set keeps an order of its own, which a later iteration of it takes anew.
    fn fills_in_order(&self, recv: VarId, method: &str) -> bool {
        let root = self.shape.copy_root(recv);
        !self.is_set(root)
            && (ORDERED_FILLING_METHODS.contains(&method) || self.keeps_insertion_order(root))
    }

    /// Whether `v` is a container keeping its insertion order: a list or dict display or
    /// comprehension, such a class called, or a value of such an inferred type.
    fn keeps_insertion_order(&self, v: VarId) -> bool {
        match self.shape.inst(v).map(|i| &i.kind) {
            Some(
                InstKind::DictLiteral { .. }
                | InstKind::AllocBuiltin {
                    kind: BuiltinKind::List | BuiltinKind::Dict,
                    ..
                },
            ) => true,
            Some(InstKind::Call { callee, .. }) if self.ordered_comprehension(callee) => true,
            _ => self
                .external_defining(v)
                .is_some_and(|s| ORDERED_CONTAINERS.contains(&s))
                || self.inferred_ty(v).is_some_and(
                    |t| matches!(&t, Ty::Inst(o) if ORDERED_CONTAINERS.contains(&o.class.as_str())),
                ),
        }
    }

    fn slot_reads(&self) -> &SlotReads {
        self.slot_reads.get_or_init(|| {
            let mut reads = SlotReads::default();
            for (load, read) in (self.slot_input)().slot_loads() {
                for value in &read.stored {
                    let root = self.shape.copy_root(*value);
                    reads.stored.entry(load).or_default().push(root);
                    reads.loads.entry(*value).or_default().push(load);
                }
            }
            reads.loads.values_mut().for_each(|l| l.sort_unstable());
            reads
        })
    }

    /// The loads reading back `v`, a value stored at a constant key of a builtin mapping or
    /// list, on some path from the store, as a variable's value is read where it was bound
    /// ([`Slots`]). A load at another key, or past a store at an unknown one, reads none.
    fn read_back(&self, v: VarId) -> impl Iterator<Item = Step> + '_ {
        let loads = self.slot_reads().loads.get(&v);
        (loads.into_iter().flatten()).map(|load| Step::Same(*load))
    }

    /// Whether the function reads `obj[index]` on every path to the instruction at `at`: a read
    /// earlier in its block, or in a block dominating it.
    fn read_before(&self, obj: VarId, index: VarId, at: (BlockId, usize)) -> bool {
        let reads = self.item_reads.get_or_init(|| {
            let mut reads = ItemReads::default();
            for bb in &self.f.blocks {
                for (i, inst) in bb.insts.iter().enumerate() {
                    if let InstKind::SubscriptLoad { obj, index, .. } = &inst.kind {
                        let key = (self.shape.copy_root(*obj), *index);
                        reads.entry(key).or_default().push((bb.id, i));
                    }
                }
            }
            reads
        });
        let doms = self.shape.dominators();
        let key = (self.shape.copy_root(obj), index);
        reads.get(&key).into_iter().flatten().any(|&(b, i)| {
            self.budget.take(1)
                && if b == at.0 {
                    i < at.1
                } else {
                    doms.dominates(b, at.0)
                }
        })
    }

    /// The inferred type of mapping `v` has text keys.
    fn text_keys(&self, v: VarId) -> bool {
        self.inferred_ty(v).is_some_and(|t| {
            matches!(&t, Ty::Inst(o) if matches!(o.args, Args::Map(..))) && items_are_text(&t)
        })
    }

    fn inferred_ty(&self, v: VarId) -> Option<Ty> {
        self.inferred.ty(v).cloned()
    }

    /// Whether `v` holds at most one element on every path to block `at`: a test of its length
    /// (`if len(v) > 1: return`, `v.pop() if len(v) == 1 else None`, also inside `or` / `and`)
    /// on the way, on the side that bounds it.
    fn bounded_to_one(&self, v: VarId, at: BlockId) -> bool {
        let root = self.shape.copy_root(v);
        let doms = self.shape.dominators();
        // The edge into `side` is on every path to `at` when `side` is entered only by it and
        // dominates `at`.
        let bounds = |(d, cond, then_bb, else_bb): LengthBranch| {
            self.bounding_side(cond, root).is_some_and(|holds| {
                let side = if holds { then_bb } else { else_bb };
                self.shape.preds(side) == [d] && doms.dominates(side, at)
            })
        };
        self.length_branches(root)
            .into_iter()
            .take_while(|_| self.budget.take(1))
            .any(bounds)
    }

    /// The branches on a comparison of `len(set)`, or on the value of a short-circuit operator
    /// one of whose operands is one, found from the function's `len()` calls.
    fn length_branches(&self, set: VarId) -> Vec<LengthBranch> {
        let lengths = self.lengths.get_or_init(|| {
            let mut lengths: FxHashMap<VarId, Vec<VarId>> = FxHashMap::default();
            for bb in &self.f.blocks {
                for (i, inst) in bb.insts.iter().enumerate() {
                    if let InstKind::Call { dst, args, .. } = &inst.kind
                        && self.external_callee((bb.id, i)) == Some("builtins.len")
                        && let Some(a) = args.first()
                    {
                        lengths
                            .entry(self.shape.copy_root(*a))
                            .or_default()
                            .push(*dst);
                    }
                }
            }
            lengths
        });
        let branched = |x: VarId, out: &mut Vec<LengthBranch>| {
            for u in self.shape.readers(x) {
                if let Use::Terminator(b) = *u
                    && let Terminator::Branch {
                        cond,
                        then_bb,
                        else_bb,
                    } = self.f.block(b).terminator
                    && cond == x
                {
                    out.push((b, x, then_bb, else_bb));
                }
            }
        };
        let mut out = Vec::new();
        for &length in lengths.get(&set).into_iter().flatten() {
            for u in self.shape.readers(length) {
                if let Use::Inst(b, i) = *u
                    && let InstKind::Compare { dst: test, .. } = self.inst_at((b, i as usize)).kind
                {
                    branched(test, &mut out);
                    for w in self.shape.readers(test) {
                        if let Use::Phi(m, k) = *w {
                            branched(self.f.block(m).phis[k as usize].dst, &mut out);
                        }
                    }
                }
            }
        }
        out
    }

    /// For a branch on `cond`, the side bounding the length of `set` to one (`Some(true)`: the
    /// test holding): `cond` compares `len(set)` with a constant, or it is the value of a
    /// short-circuit `or` (`and`) one of whose operands does so on its failing (holding) side,
    /// which the whole failing (holding) implies of every operand.
    fn bounding_side(&self, cond: VarId, set: VarId) -> Option<bool> {
        if let Some(holds) = self.length_at_most_one(cond, set) {
            return Some(holds);
        }
        let heki_ir::walk::Def::Phi(merge, i) = self.shape.def(cond) else {
            return None;
        };
        let incoming = &self.f.block(merge).phis[i as usize].incoming;
        // Each operand but the last branches to the merge on the side that decides the whole
        // (holding for `or`, failing for `and`), and the last jumps there: the other side of the
        // whole is then known of every operand.
        let side = |&(pred, x): &(BlockId, VarId)| match &self.f.block(pred).terminator {
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } if *cond == x && (*then_bb == merge) != (*else_bb == merge) => {
                Some(Some(*else_bb == merge))
            }
            other => matches!(other, Terminator::Jump(to) if *to == merge).then_some(None),
        };
        let sides = incoming.iter().map(side).collect::<Option<Vec<_>>>()?;
        let known = sides.iter().flatten().next().copied()?;
        let one_last = sides.iter().filter(|s| s.is_none()).count() == 1;
        let shaped = one_last && sides.iter().flatten().all(|&s| s == known);
        let bounded = incoming
            .iter()
            .any(|(_, x)| self.length_at_most_one(*x, set) == Some(known));
        (shaped && bounded).then_some(known)
    }

    /// For a branch on `cond`, a comparison of `len(set)` with a constant: `Some(true)` when the
    /// test holding bounds the length to one, `Some(false)` when its failing does.
    fn length_at_most_one(&self, cond: VarId, set: VarId) -> Option<bool> {
        let InstKind::Compare { op, lhs, rhs, .. } = &self.shape.inst(cond)?.kind else {
            return None;
        };
        let measured = |x: VarId| match self.shape.inst(x).map(|i| &i.kind) {
            Some(InstKind::Call { args, .. })
                if self.external_defining(x) == Some("builtins.len") =>
            {
                args.first()
                    .is_some_and(|a| self.shape.copy_root(*a) == set)
            }
            _ => false,
        };
        let (op, n) = match (measured(*lhs), measured(*rhs)) {
            (true, false) => (*op, self.shape.int_const(*rhs)?),
            (false, true) => (flip(*op), self.shape.int_const(*lhs)?),
            _ => return None,
        };
        // `len op n`: does it holding (or failing) leave at most one element?
        let holds = match op {
            CompareOpKind::Eq => n <= 1,
            CompareOpKind::Lt => n <= 2,
            CompareOpKind::LtE => n <= 1,
            _ => false,
        };
        let fails = match op {
            CompareOpKind::Gt => n <= 1,
            CompareOpKind::GtE => n <= 2,
            CompareOpKind::NotEq => (0..=1).contains(&n),
            _ => false,
        };
        match (holds, fails) {
            (true, _) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }

    /// The ends at node `node` and the nodes its order passes on to.
    fn order_node(
        &self,
        (v, kind, tie, entries): Node,
        ends_of: &mut Vec<(OrderEnd, Option<u32>)>,
        end_ids: &mut FxHashMap<(OrderEnd, Option<u32>), usize>,
    ) -> (KeySet<usize>, Vec<Node>) {
        let mut own = KeySet::new();
        let mut next = Vec::new();
        // A list sorted in place (`items.sort()`) holds no order, as `sorted(items)` does not,
        // unless its key may tie two elements: then it keeps their order.
        if kind != Kind::Element && self.sorted_in_place(v) {
            return (own, next);
        }
        // The entries of one directory on the branch the flow came by (`paths = root.iterdir()
        // if flat else root.rglob("*")`): their names differ there, whatever the other branch
        // holds.
        let entries = kind == Kind::Ordered && (entries || self.lists_one_directory(v));
        if entries && (self.sorts().named).contains(&self.shape.copy_root(v)) {
            return (own, next);
        }
        let tie = match tie {
            None if kind != Kind::Element => self.tied_in_place(v),
            tie => tie,
        };
        for u in self.shape.readers(v) {
            let mut steps = Vec::new();
            // A choice, a copy or `list()` keeps the entries the value holds.
            let kept = entries
                && match *u {
                    Use::Phi(..) => true,
                    Use::Inst(b, i) => self.keeps_entries((b, i as usize), v),
                    Use::Terminator(_) => false,
                };
            match *u {
                Use::Phi(b, i) => steps.push(Step::To(self.f.block(b).phis[i as usize].dst, kind)),
                Use::Terminator(b) => {
                    // A tuple display is returned item by item ([`Self::placed`]).
                    if let Terminator::Return(Some(r)) = self.f.block(b).terminator
                        && r == v
                        && self.record(v).is_none()
                    {
                        steps.push(Step::End(OrderEnd::Return));
                    }
                }
                Use::Inst(b, i) => {
                    self.order_uses((b, i as usize), (v, kind, entries), &mut steps);
                }
            }
            for step in steps {
                match step {
                    Step::To(w, k) => next.push((w, k, tie, kept)),
                    // The first tying sort on the way names the key.
                    Step::Tie(w, k, key) => {
                        next.push((w, k, tie.or(Some(self.tie_id(&key))), false));
                    }
                    Step::Same(w) => next.push((w, kind, tie, entries)),
                    Step::End(end) => {
                        let id = *end_ids.entry((end.clone(), tie)).or_insert_with(|| {
                            ends_of.push((end, tie));
                            ends_of.len() - 1
                        });
                        own.insert(id);
                    }
                }
            }
        }
        (own, next)
    }

    /// Whether the instruction at `at` passes on the entries of one directory `v` holds: a copy,
    /// `list(v)`.
    fn keeps_entries(&self, at: (BlockId, usize), v: VarId) -> bool {
        match &self.inst_at(at).kind {
            InstKind::Copy { .. } => true,
            InstKind::Call { args, .. } => {
                args.as_slice() == [v] && self.external_callee(at) == Some("builtins.list")
            }
            _ => false,
        }
    }

    /// What the instruction at `at` does with the order `v` carries (`entries`: `v` holds the
    /// entries of one directory, [`Node`]).
    fn order_uses(
        &self,
        at: (BlockId, usize),
        (v, kind, entries): (VarId, Kind, bool),
        out: &mut Vec<Step>,
    ) {
        let inst = self.inst_at(at);
        let derived = |dst: VarId| Step::To(dst, kind);
        // One element (of a loop, or picked): what is built of it holds that element only.
        let element = kind != Kind::Ordered;
        match &inst.kind {
            InstKind::Copy { dst, .. } => out.push(derived(*dst)),
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::List | BuiltinKind::Tuple | BuiltinKind::Dict,
                ..
            }
            | InstKind::DictLiteral { dst, .. } => {
                // A display of one element holds that element only.
                let held = if element { kind } else { Kind::Ordered };
                out.push(Step::To(*dst, held));
                self.placed(*dst, v, out);
                // A template holds the tuple of its values (`Template.values`), and its text
                // and `repr` show them in that order.
                if let Some(template) = self.f.template_holding(*dst) {
                    out.push(Step::To(template, held));
                }
                if matches!(inst.kind, InstKind::DictLiteral { .. }) {
                    out.extend(self.read_back(v));
                }
            }
            InstKind::Format { dst, .. } | InstKind::Convert { dst, .. } => out.push(derived(*dst)),
            // Iterating a value in a set's order takes its elements in that order: a loop or a
            // comprehension (each element), a generator expression (the whole value).
            InstKind::MakeIter { dst, iterable, .. } if *iterable == v && !element => {
                for u in self.shape.readers(*dst) {
                    if let Use::Inst(b, i) = *u
                        && let InstKind::IterNext { dst: e, iter, .. } =
                            &self.f.block(b).insts[i as usize].kind
                        && *iter == *dst
                    {
                        out.push(Step::To(*e, Kind::Element));
                    }
                }
            }
            InstKind::MakeGenExpr {
                dst, outer_iter, ..
            } if *outer_iter == v && !element => out.push(Step::To(*dst, Kind::Ordered)),
            // An attribute of an element is computed from it (`entry.name`).
            InstKind::AttrLoad { dst, obj, .. } if *obj == v && element => out.push(derived(*dst)),
            InstKind::BuildString { dst, parts } => {
                out.push(self.concatenated(*dst, parts, v, kind));
            }
            InstKind::BinOp {
                dst,
                op: BinOpKind::Add | BinOpKind::Mod,
                lhs,
                rhs,
                ..
            } => out.push(self.concatenated(*dst, &[*lhs, *rhs], v, kind)),
            InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                key_const,
                is_slice,
                ..
            } => {
                // An item of a tuple display is the item placed there ([`Self::placed`]), and
                // one of the order a call returns a flow of its own ([`Self::result_item`]).
                let at_place = !*is_slice && self.shape.int_const(*index).is_some();
                if *obj == v
                    && (at_place && self.record(v).is_some()
                        || !element && self.result_item(v, *index, at.0).is_some())
                {
                    return;
                }
                // A slice of an ordered sequence keeps its order. An item read by position from
                // one that may hold two items is a pick; an item looked up by key, or by an
                // element, is that key's, and so is one read from an attribute's container at a
                // computed key that is not a number (the attribute's value is not known here: a
                // mapping looked up by key far more often than a list read by position).
                let picked = *obj == v
                    && key_const.is_none()
                    && !self.looked_up(*obj, *index)
                    && !self.bounded_to_one(*obj, at.0);
                if *obj == v && *is_slice {
                    out.push(derived(*dst));
                } else if picked && !element && !self.keyed_attribute_read(*obj, *index) {
                    out.push(Step::To(*dst, Kind::Picked));
                } else if picked && element || *obj != v && element {
                    out.push(derived(*dst));
                }
            }
            InstKind::SubscriptStore {
                obj,
                index,
                value,
                key_const,
                ..
            } if *obj != v => {
                if *value == v {
                    out.extend(self.read_back(v));
                }
                // A key read from the mapping before is in it: storing at it again keeps the
                // mapping's order, and a value computed from the element that is the key is that
                // key's alone.
                let own_key = *index == v && *value != v
                    || element && self.elements.contains(&self.shape.copy_root(*index));
                let rewritten = own_key && self.read_before(*obj, *index, at);
                if !rewritten {
                    let root = self.shape.copy_root(*obj);
                    // A value stored at a constant key is that key's: it does not put the
                    // attribute's whole container in order (`self.db["names"] = names`).
                    if key_const.is_none() || *index == v {
                        out.extend(self.stored_into(root, inst.span));
                    }
                    out.push(Step::To(root, Kind::Ordered));
                }
            }
            InstKind::AttrStore { obj, attr, value } if *value == v && !element => {
                let attrs = self.attrs_of(*obj, attr);
                if !attrs.is_empty() && !self.attr_sorted_in_place(*obj, attr) {
                    out.push(Step::End(OrderEnd::Stored {
                        span: inst.span,
                        attrs,
                    }));
                }
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                kwargs,
                ..
            } if *recv == v => {
                // What a method makes of one element is that element's (`entry.name.split(".")`).
                if self.keeping_method(at, method) {
                    out.push(derived(*dst));
                } else {
                    self.order_call(at, (*dst, args, kwargs), (v, kind, entries), out);
                }
            }
            InstKind::MethodCall { recv, method, .. }
                if matches!(method.as_str(), "write" | "writelines")
                    && let Some(stream) = self.written_stream(*recv) =>
            {
                out.push(Step::End(OrderEnd::Output {
                    span: inst.span,
                    symbol: format!("{stream}.{method}"),
                }));
            }
            InstKind::MethodCall { recv, method, .. }
                if FILLING_METHODS.contains(&method.as_str())
                    && !matches!(self.callees.get(&at), Some(Callee::Project(..)))
                    && self.fills_in_order(*recv, method) =>
            {
                let root = self.shape.copy_root(*recv);
                out.extend(self.stored_into(root, inst.span));
                out.push(Step::To(root, Kind::Ordered));
            }
            // Text made of one element is that element's (`"bad name {}".format(name)`).
            InstKind::MethodCall { dst, method, .. }
                if matches!(method.as_str(), "join" | "format") =>
            {
                out.push(derived(*dst));
            }
            // A comprehension lowered as a function of its own before Python 3.12 is handed
            // what it iterates (`.0`).
            InstKind::Call {
                dst,
                callee,
                callee_var: None,
                args,
                ..
            } if !element && args.first() == Some(&v) && self.ordered_comprehension(callee) => {
                out.push(Step::To(*dst, Kind::Ordered));
            }
            InstKind::Call {
                dst, args, kwargs, ..
            }
            | InstKind::MethodCall {
                dst, args, kwargs, ..
            } => self.order_call(at, (*dst, args, kwargs), (v, kind, entries), out),
            _ => {}
        }
    }

    /// What the tuple display `display` holding `v` passes on of it at the places of `v`: the
    /// reads at those places are `v` itself, and a return of the display returns it there.
    /// A read at another place holds another item: a display is a record, not a sequence in
    /// the order of its items.
    fn placed(&self, display: VarId, v: VarId, out: &mut Vec<Step>) {
        let Some(elems) = self.record(display) else {
            return;
        };
        let at_v = |place: i64| {
            let place = if place < 0 {
                place + elems.len() as i64
            } else {
                place
            };
            usize::try_from(place).is_ok_and(|p| elems.get(p) == Some(&v))
        };
        let places = self.places();
        for read in places.reads.get(&display).into_iter().flatten() {
            if at_v(read.place) {
                out.push(Step::Same(read.dst));
            }
        }
        if places.returned.contains(&display) {
            for (place, _) in elems.iter().enumerate().filter(|(_, e)| **e == v) {
                out.push(Step::End(OrderEnd::ReturnItem(place as u8)));
            }
        }
    }

    /// What text or a sequence `dst` concatenated from `operands`, one of them `v`, carries. Text
    /// made from one element is that element's, unless it is added onto what a loop has built so
    /// far (another operand is a phi, also formatted), which then holds the elements in order.
    fn concatenated(&self, dst: VarId, operands: &[VarId], v: VarId, kind: Kind) -> Step {
        let onto_carried = operands.iter().filter(|&&x| x != v).any(|&x| {
            let x = match self.shape.inst(x).map(|i| &i.kind) {
                Some(InstKind::Format { value, .. } | InstKind::Convert { value, .. }) => *value,
                _ => x,
            };
            matches!(
                self.shape.def(self.shape.copy_root(x)),
                heki_ir::walk::Def::Phi(..)
            )
        });
        let kind = if onto_carried { Kind::Ordered } else { kind };
        Step::To(dst, kind)
    }

    /// The stream `recv` writes to, as a report names it: `sys.stdout` or `sys.stderr`, or a
    /// file the function opens (`open(...)`, `io.open(...)`, `Path.open(...)`, also bound by a
    /// `with`).
    fn written_stream(&self, recv: VarId) -> Option<String> {
        let root = self.shape.copy_root(recv);
        let opened = |v: VarId| {
            matches!(
                self.external_defining(self.shape.copy_root(v)),
                Some("builtins.open" | "io.open" | "pathlib.Path.open")
            )
        };
        match &self.shape.inst(root)?.kind {
            InstKind::AttrLoad { obj, attr, .. }
                if matches!(attr.as_str(), "stdout" | "stderr")
                    && matches!(self.types.get(obj), Some(Val::Ref(m)) if m == "sys") =>
            {
                Some(format!("sys.{attr}"))
            }
            InstKind::EnterWith { mgr, .. } if opened(*mgr) => Some("open()".to_owned()),
            InstKind::Call { .. } | InstKind::MethodCall { .. } if opened(root) => {
                Some("open()".to_owned())
            }
            _ => None,
        }
    }

    /// What the call at `at` does with the order `v` carries as one of its arguments.
    fn order_call(
        &self,
        at: (BlockId, usize),
        (dst, args, kwargs): CallParts<'_>,
        (v, kind, entries): (VarId, Kind, bool),
        out: &mut Vec<Step>,
    ) {
        let span = self.inst_at(at).span;
        // The message of an exception of a project class reaching a builtin exception, which
        // keeps the message as `ValueError` does.
        if kind == Kind::Ordered
            && args.contains(&v)
            && let Some(class) = self.raised_project_exception(at, dst)
        {
            out.push(Step::End(OrderEnd::Output {
                span,
                symbol: class.clone(),
            }));
        }
        if let Some(call) = self.calls.get(&at) {
            for (callee, params) in call.candidates {
                let bound = params
                    .iter()
                    .filter(|(_, a)| *a == v)
                    .map(|(p, _)| *p)
                    .chain((call.recv == Some(v)).then_some(0));
                for param in bound {
                    out.push(Step::End(OrderEnd::Arg {
                        site: call.span,
                        callee: callee.clone(),
                        param,
                        handed: match kind {
                            Kind::Ordered => Handed::Ordered,
                            Kind::Picked => Handed::Picked,
                            Kind::Element => Handed::Each,
                        },
                    }));
                }
            }
            if kind != Kind::Ordered {
                out.push(Step::To(dst, kind));
            }
            return;
        }
        match self.callees.get(&at) {
            Some(Callee::External(symbol)) => {
                // Sorted or picked by a key that may tie two elements: the ties keep the order.
                if let Some((_, next)) = KEYED_BUILTINS.iter().find(|(k, _)| k == symbol)
                    && kind == Kind::Ordered
                    && args == [v]
                    && let Some(ties) = self.key_ties(v, kwargs, entries)
                {
                    out.push(Step::Tie(dst, *next, ties));
                    return;
                }
                if ORDER_FREE_BUILTINS.contains(&symbol.as_str()) {
                    return;
                }
                if KEEPING_BUILTINS.contains(&symbol.as_str()) {
                    // `next()` of a value in a set's order picks its first element.
                    let kind = match (symbol.as_str(), kind) {
                        ("builtins.next", Kind::Ordered) => Kind::Picked,
                        _ => kind,
                    };
                    out.push(Step::To(dst, kind));
                    return;
                }
                // The text of a warning (the rule counts it only under a setting).
                let message = kwargs
                    .iter()
                    .any(|(name, x)| name.as_deref() == Some("message") && *x == v);
                if symbol == "warnings.warn"
                    && kind == Kind::Ordered
                    && (args.first() == Some(&v) || message)
                {
                    out.push(Step::End(OrderEnd::Output {
                        span,
                        symbol: symbol.clone(),
                    }));
                    return;
                }
                if let Some(output) = self.written_output(span, (dst, args, kwargs), symbol, v) {
                    // One element at a time writes the set's order only where the writes add
                    // up: a stream. A picked element is written as the whole value is, but a
                    // raised message holding it names one element, whichever comes first.
                    let reaches = match kind {
                        Kind::Ordered => true,
                        Kind::Picked => appends(symbol) || !is_builtin_exception(symbol),
                        Kind::Element => appends(symbol),
                    };
                    if reaches && kind == Kind::Element && self.progress_line(v, at) {
                        out.push(Step::End(OrderEnd::Progress {
                            span,
                            symbol: symbol.to_owned(),
                        }));
                    } else if reaches {
                        out.push(Step::End(output));
                    }
                    // A serializer's text keeps the order too (`json.dumps`).
                    out.push(Step::To(dst, kind));
                    return;
                }
                if kind != Kind::Ordered {
                    out.push(Step::To(dst, kind));
                }
            }
            _ if kind != Kind::Ordered => out.push(Step::To(dst, kind)),
            _ => {}
        }
    }

    /// The project class of the exception the call at `at` (defining `dst`) constructs, when
    /// the class's bases reach a builtin exception and no project class on the way defines
    /// `__str__`: its message is shown as a builtin exception's is. A call of anything else
    /// returning such an exception (a factory) is a call like any other.
    fn raised_project_exception(&self, at: (BlockId, usize), dst: VarId) -> Option<&'c String> {
        let Some(Val::Inst(class, _)) = self.types.get(&dst) else {
            return None;
        };
        let project = self.cx.project;
        let names_class = |name: &str| project.canonical(name) == project.canonical(class);
        let constructed = match &self.inst_at(at).kind {
            InstKind::Call {
                callee_var: Some(c),
                ..
            } => matches!(self.types.get(c), Some(Val::Ref(n) | Val::Class(n)) if names_class(n)),
            InstKind::MethodCall { recv, method, .. } => matches!(
                self.types.get(recv),
                Some(Val::Ref(owner))
                    if names_class(&project.object_named(&format!("{owner}.{method}"), self.cx.asker()))
            ),
            _ => false,
        };
        let raised = constructed
            && project.is_project_class(class)
            && (project.mro_of(class).iter())
                .any(|c| is_builtin_exception(c) || c == "builtins.BaseException")
            && project.mro_definition(class, "__str__", false).is_none();
        raised.then_some(class)
    }

    /// The output end of the call at `at` to `symbol` when it writes `v` in order: a catalog
    /// output call whose written argument is `v` and whose sorting keyword is established
    /// false, or a builtin exception constructed with `v` as its message.
    fn written_output(
        &self,
        span: Span,
        (_, args, kwargs): CallParts<'_>,
        symbol: &str,
        v: VarId,
    ) -> Option<OrderEnd> {
        let end = || {
            Some(OrderEnd::Output {
                span,
                symbol: symbol.to_owned(),
            })
        };
        if is_builtin_exception(symbol) {
            return args.contains(&v).then(end).flatten();
        }
        let out = self.cx.catalog(symbol)?.writes_in_order.as_ref()?;
        let written = match (out.arg, &out.param) {
            (None, None) => args.contains(&v),
            (arg, param) => {
                arg.is_some_and(|k| args.get(k as usize) == Some(&v))
                    || param.as_deref().is_some_and(|p| {
                        kwargs
                            .iter()
                            .any(|(name, x)| name.as_deref() == Some(p) && *x == v)
                    })
            }
        };
        if !written {
            return None;
        }
        let sorts = match &out.sorted_by {
            None => false,
            Some(keyword) => match kwargs
                .iter()
                .find(|(name, _)| name.as_deref() == Some(keyword))
            {
                None => out.sorted_by_default,
                Some((_, x)) => self.shape.bool_const(*x) != Some(false),
            },
        };
        (!sorts).then(end).flatten()
    }
}

/// Whether the output `symbol` adds what each call writes to what earlier calls wrote: a stream
/// (`print`, `pprint.pprint`, a stream's `write`). A raise is not one: an exception raised for one
/// element at a time names the first element that fails, which follows the set's order only when
/// two of them fail.
pub fn appends(symbol: &str) -> bool {
    matches!(symbol, "builtins.print" | "pprint.pprint" | "pprint.pp")
        || symbol.ends_with(".write")
        || symbol.ends_with(".writelines")
}

/// Whether an output chain ends at `warnings.warn`, an output only under the rule's setting.
pub fn warns(chain: &SharedChain) -> bool {
    chain.last().is_some_and(|o| o.callee == "warnings.warn")
}

/// `a op b` read as `b op' a`.
fn flip(op: CompareOpKind) -> CompareOpKind {
    match op {
        CompareOpKind::Lt => CompareOpKind::Gt,
        CompareOpKind::LtE => CompareOpKind::GtE,
        CompareOpKind::Gt => CompareOpKind::Lt,
        CompareOpKind::GtE => CompareOpKind::LtE,
        other => other,
    }
}

/// A builtin exception class, whose constructor keeps its message.
pub fn is_builtin_exception(symbol: &str) -> bool {
    symbol.strip_prefix("builtins.").is_some_and(|name| {
        !name.contains('.') && (name.ends_with("Error") || name.ends_with("Exception"))
    })
}

/// Inputs distinguished by one sort key. One definition can distinguish entries of a
/// directory by their names and another by the paths themselves.
#[derive(Clone, Copy, Default)]
struct KeyFacts {
    elements: bool,
    items: bool,
    entries: bool,
}

impl KeyFacts {
    fn of(g: &IrFunction, keeps_call: bool) -> Self {
        if g.kind != heki_ir::FunctionKind::Sync || !keeps_call {
            return Self::default();
        }
        let shape = FnShape::new(g);
        let budget = Budget::of_function("EFF112 total key", g);
        let elements = total_key(g, false, &shape, &budget);
        Self {
            elements,
            items: elements || total_key(g, true, &shape, &budget),
            entries: elements || name_key_function(g, &shape),
        }
    }

    fn common(self, other: Self) -> Self {
        Self {
            elements: self.elements && other.elements,
            items: self.items && other.items,
            entries: self.entries && other.entries,
        }
    }
}

/// Group definitions once per module. Read the bodies for a name only on its first use as a
/// key, even when many functions sort with it. The index lives only as long as the module IR.
#[derive(Default)]
pub(crate) struct SortKeys {
    by_name: std::cell::OnceCell<FxHashMap<String, Definitions>>,
    /// Sibling closures share their enclosing functions' local imports and shadowing names.
    scopes: std::cell::RefCell<FxHashMap<heki_ir::FunctionId, crate::resolver::LocalNames>>,
}

#[derive(Default)]
struct Definitions {
    functions: Vec<heki_ir::FunctionId>,
    facts: std::cell::OnceCell<KeyFacts>,
}

impl SortKeys {
    fn facts(&self, cx: &TypeCtx<'_>, name: &str) -> KeyFacts {
        let index = self.by_name.get_or_init(|| {
            let mut by_name: FxHashMap<String, Definitions> = FxHashMap::default();
            for f in &cx.ir().functions {
                by_name
                    .entry(func_qualname(f).to_owned())
                    .or_default()
                    .functions
                    .push(f.id);
            }
            by_name
        });
        index
            .get(name)
            .map(|group| {
                *group.facts.get_or_init(|| {
                    group
                        .functions
                        .iter()
                        .map(|&id| {
                            let g = cx.ir().function(id);
                            let keeps =
                                crate::decorators::all_keep(&g.decorators, cx.module, |d| {
                                    d.keeps_call
                                });
                            KeyFacts::of(g, keeps)
                        })
                        .reduce(KeyFacts::common)
                        .unwrap_or_default()
                })
            })
            .unwrap_or_default()
    }
}

/// Whether the function `g`, a sort's key, tells every pair of elements apart: every value it
/// can return holds its one parameter, as the value itself or as an item of a tuple (not unpacked
/// with `*`: `(*a(n), *n)` ties) (`lambda n: (n.lower(), n)`, `lambda n: (alias[n], n) if n in alias else (n, "")`, the
/// values of a conditional expression followed through its phi); for the items of a mapping
/// (`items`), the key may stand for the parameter (`kv[0]`). Two values that hold the element at
/// the same place differ for two elements; values of different places tie only when a part of
/// one equals another element at the other's place (`(alias[m], m)` and `(n, "")` for an element
/// `""` aliased to `n`), a missed report.
fn total_key(g: &IrFunction, items: bool, shape: &FnShape<'_>, budget: &Budget) -> bool {
    let [p] = g.params.as_slice() else {
        return false;
    };
    let whole = |v: VarId| {
        let root = shape.copy_root(v);
        root == p.var
            || items
                && matches!(shape.inst(root).map(|i| &i.kind),
                    Some(InstKind::SubscriptLoad { obj, index, .. })
                        if shape.copy_root(*obj) == p.var && shape.int_const(*index) == Some(0))
    };
    let Some(returned) = key_returns(g).collect::<Option<Vec<_>>>() else {
        return false;
    };
    // A value with the phi defining it, if one does.
    let node = |v: VarId| {
        let root = shape.copy_root(v);
        let phi = match shape.def(root) {
            heki_ir::walk::Def::Phi(b, i) => Some((b, i)),
            _ => None,
        };
        (root, phi)
    };
    // A value that holds no element ends the walk; a phi goes on to its incoming values.
    let tie = reach(
        budget,
        returned.iter().map(|r| node(*r)),
        |(_, phi), next| {
            let incoming = phi
                .iter()
                .flat_map(|&(b, i)| &g.block(b).phis[i as usize].incoming);
            next.extend(incoming.map(|(_, w)| node(*w)));
        },
        |(v, phi)| {
            let holds = whole(v)
                || matches!(shape.inst(v).map(|i| &i.kind),
                    Some(InstKind::AllocBuiltin { kind: BuiltinKind::Tuple, elems, .. })
                        if (elems.iter().enumerate())
                            .any(|(k, e)| whole(*e) && !shape.is_starred(v, k)));
            match phi {
                _ if holds => Visit::Prune,
                Some(_) => Visit::Expand,
                None => Visit::Stop(()),
            }
        },
    );
    !returned.is_empty() && matches!(tie, Answer::Known(None))
}

/// Whether the function `g`, a sort's key, returns the name of its one parameter on every path
/// (`lambda p: p.name`): a `return` without a value gives `None` for some elements.
fn name_key_function(g: &IrFunction, shape: &FnShape<'_>) -> bool {
    let [p] = g.params.as_slice() else {
        return false;
    };
    key_returns(g).all(|r| {
        r.is_some_and(|r| {
            matches!(
                shape.inst(shape.copy_root(r)).map(|i| &i.kind),
                Some(InstKind::AttrLoad { obj, attr, .. })
                    if attr == "name" && shape.copy_root(*obj) == p.var
            )
        })
    })
}

/// What each `return` of the function `g`, a sort's key, returns (`None`: a `return` without a
/// value, or the end of a body). A lambda has one, and a conditional expression in it adds
/// blocks that do not return.
fn key_returns(g: &IrFunction) -> impl Iterator<Item = Option<VarId>> + '_ {
    (g.blocks.iter()).filter_map(|b| match b.terminator {
        Terminator::Return(r) => Some(r),
        _ => None,
    })
}

/// A call's result, positional arguments, and keyword arguments.
type CallParts<'a> = (VarId, &'a [VarId], &'a [(Option<String>, VarId)]);

/// What iterating a value of type `t` yields (a mapping's keys) is text, or tuples of text.
fn items_are_text(t: &Ty) -> bool {
    let item = match t {
        Ty::Inst(crate::types::Obj {
            args: Args::Items(e) | Args::Map(e, _),
            ..
        }) => e.as_ref(),
        _ => return false,
    };
    let text = |e: &Elem| matches!(e, Elem::Of(Ty::Inst(x)) if x.class == "builtins.str" || x.class == "builtins.bytes");
    match item {
        Elem::Of(Ty::Inst(i)) if i.class == "builtins.tuple" => match &i.args {
            Args::Tuple(parts) => !parts.is_empty() && parts.iter().all(text),
            Args::Items(e) => text(e),
            _ => false,
        },
        e => text(e),
    }
}

// ----------------------------------------------------------------------------- resolution

/// The attribute `a` a method `callee` returns, as the call on a receiver of the classes `recv`
/// reads it: an attribute of the method's own class (`self.attr`) is the receiver's, so a store
/// in a sibling class deriving from the same base does not match it.
fn on_receiver(a: &AttrRef, callee: &FuncKey, recv: &[String]) -> Vec<AttrRef> {
    let own = (callee.fqn().rsplit_once('.')).is_some_and(|(class, _)| class == a.class);
    if !own || recv.is_empty() {
        return vec![a.clone()];
    }
    (recv.iter())
        .map(|class| AttrRef {
            class: class.clone(),
            attr: a.attr.clone(),
        })
        .collect()
}

/// Resolves a function's flows against its callees' facts: what each call returns in a set's
/// order, what each parameter reaches.
pub struct Resolver<'i> {
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
}

/// What a source of a function carries: a set's order (the first origin, in the order of
/// [`OrderOrigin`]), and the parameters whose order it may be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Carried {
    pub origin: Option<Arc<OrderOrigin>>,
    pub params: u64,
    /// The attributes whose order it may be.
    pub attrs: BTreeSet<AttrRef>,
}

impl Carried {
    /// What a parameter's or an attribute read's flow carries, which no callee changes; nothing
    /// for the other sources.
    fn own(source: &OrderSource) -> Self {
        match source {
            OrderSource::Param(i) => Carried {
                params: 1u64 << i,
                ..Carried::default()
            },
            OrderSource::Attr { attrs, .. } => Carried {
                attrs: attrs.iter().cloned().collect(),
                ..Carried::default()
            },
            OrderSource::Take(_) | OrderSource::Result { .. } => Carried::default(),
        }
    }
}

/// The attributes whose order the function returns and the parameters it stores in an
/// attribute itself ([`SetOrderFacts::returns_attrs`], [`SetOrderFacts::stores_params`]), from
/// what each of its `flows` carries. Only a store of the function's own counts: a parameter
/// stored further down a chain of calls (a constructor handing it on) is kept by objects the
/// caller never sees.
fn attr_facts(flows: &[OrderFlow], carried: &[Carried]) -> (Vec<AttrRef>, Vec<(u8, AttrRef)>) {
    let mut returns = BTreeSet::new();
    let mut stores = BTreeSet::new();
    for (flow, carries) in flows.iter().zip(carried) {
        for end in &flow.ends {
            match end {
                OrderEnd::Return | OrderEnd::ReturnItem(_) => {
                    returns.extend(carries.attrs.iter().cloned());
                }
                OrderEnd::Stored { attrs, .. } => {
                    for i in (0..64u8).filter(|i| carries.params & (1u64 << i) != 0) {
                        stores.extend(attrs.iter().map(|a| (i, a.clone())));
                    }
                }
                _ => {}
            }
        }
    }
    (returns.into_iter().collect(), stores.into_iter().collect())
}

impl Join for Carried {
    /// Join `other` in: whether this grew.
    fn join(&mut self, other: &Self) -> bool {
        let mut grew = other.params & !self.params != 0;
        self.params |= other.params;
        for a in &other.attrs {
            grew |= self.attrs.insert(a.clone());
        }
        if let Some(o) = &other.origin
            && self.origin.as_ref().is_none_or(|kept| o < kept)
        {
            self.origin = Some(Arc::clone(o));
            grew = true;
        }
        grew
    }
}

impl<'i> Resolver<'i> {
    pub fn new(summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>) -> Self {
        Self { summary_of }
    }

    fn facts(&self, f: &FuncKey) -> Option<&'i SetOrderFacts> {
        (self.summary_of)(f)?.set_order.as_deref()
    }

    /// What each flow of `facts` (of `function`, in file `path`) carries: its own take, its
    /// parameter, or for a call's result, what a callee returns in a set's order, and what an
    /// argument carries that a callee returns the order of. The last is a fixpoint over the
    /// flows: a flow is visited again only when what it carries grows (its parameters, or an
    /// earlier origin), which bounds the visits.
    pub fn carried(&self, function: &FuncKey, path: &Path, facts: &SetOrderFacts) -> Vec<Carried> {
        let base: Vec<Carried> = facts
            .flows
            .iter()
            .map(|flow| match &flow.source {
                OrderSource::Take(take) => Carried {
                    origin: Some(Arc::new(OrderOrigin {
                        function: function.clone(),
                        at: Place::new(path, take.span),
                        how: take.how,
                        ties: take.ties.clone(),
                        via: Vec::new(),
                    })),
                    ..Carried::default()
                },
                OrderSource::Param(_) | OrderSource::Attr { .. } => Carried::own(&flow.source),
                OrderSource::Result {
                    span,
                    callees,
                    recv,
                    item,
                } => Carried {
                    origin: callees
                        .iter()
                        .filter_map(|callee| {
                            let cf = self.facts(callee).filter(|cf| cf.returns_at(None, *item))?;
                            let origin = cf.returns.as_ref()?;
                            let hop = Arc::new(CallHop {
                                caller: function.clone(),
                                callee: callee.fqn(),
                                span: *span,
                                path: path.to_path_buf(),
                            });
                            let via = std::iter::once(hop)
                                .chain(origin.via.iter().cloned())
                                .collect();
                            Some(Arc::new(OrderOrigin {
                                via,
                                ..(**origin).clone()
                            }))
                        })
                        .min(),
                    params: 0,
                    attrs: callees
                        .iter()
                        .filter_map(|callee| Some((callee, self.facts(callee)?)))
                        .filter(|(_, cf)| cf.returns_at(None, *item))
                        .flat_map(|(callee, cf)| {
                            cf.returns_attrs
                                .iter()
                                .flat_map(|a| on_receiver(a, callee, recv))
                        })
                        .collect(),
                },
            })
            .collect();
        // The flows of each call's result: the whole result, and its items read at a place.
        let mut result_at: FxHashMap<Span, Vec<(usize, Option<u8>)>> = FxHashMap::default();
        for (i, flow) in facts.flows.iter().enumerate() {
            if let OrderSource::Result { span, item, .. } = &flow.source {
                result_at.entry(*span).or_default().push((i, *item));
            }
        }
        // `feeds[i]`: the flows whose order reaches the result of flow `i`'s call, through a
        // callee returning the parameter they are; `fed[j]`: the results flow `j` feeds.
        let mut feeds: Vec<Vec<(usize, bool)>> = vec![Vec::new(); facts.flows.len()];
        let mut fed: Vec<Vec<usize>> = vec![Vec::new(); facts.flows.len()];
        for (j, flow) in facts.flows.iter().enumerate() {
            for end in &flow.ends {
                let OrderEnd::Arg {
                    site,
                    callee,
                    param,
                    handed,
                } = end
                else {
                    continue;
                };
                let Some(cf) = self.facts(callee) else {
                    continue;
                };
                let returned = cf.returns_params & (1u64 << param) != 0;
                let results = result_at.get(site).filter(|_| returned);
                for &(i, item) in results.into_iter().flatten() {
                    if cf.returns_at(Some(*param), item) {
                        feeds[i].push((j, *handed != Handed::Ordered));
                        fed[j].push(i);
                    }
                }
            }
        }
        let budget = Budget::unmetered("EFF112 carried orders");
        let spec = Sparse {
            nodes: facts.flows.len(),
            readers: &|j, out| out.extend(fed[j].iter().copied()),
            // Each visit after the first adds a parameter, an attribute, or an earlier origin.
            max_visits: 128,
        };
        let solved = fixpoint(&budget, spec, |i, solved: &Facts<Carried>| {
            let mut fact = base[i].clone();
            let solved_feeds = feeds[i]
                .iter()
                .filter_map(|&(j, each)| Some((solved.get(j)?, each)));
            for (from, each) in solved_feeds {
                // What a call returns for one element of the set at a time is in no order: only
                // the parameters pass on.
                fact.join(&Carried {
                    origin: from.origin.clone().filter(|_| !each),
                    params: from.params,
                    attrs: if each {
                        BTreeSet::new()
                    } else {
                        from.attrs.clone()
                    },
                });
            }
            Some(fact)
        });
        // Past the visit limit nothing is decided: no source carries anything.
        let solved = solved.map(Facts::into_vec).open_means(Vec::new());
        (0..base.len())
            .map(|i| solved.get(i).cloned().flatten().unwrap_or_default())
            .collect()
    }

    /// The attributes an end stores what it carries in: those it stores in itself, or those the
    /// callee stores the parameter in that it hands one whole value at a time.
    pub fn stored_attrs(&self, end: &OrderEnd) -> Vec<AttrRef> {
        match end {
            OrderEnd::Stored { attrs, .. } => attrs.clone(),
            OrderEnd::Arg {
                callee,
                param,
                handed: Handed::Ordered,
                ..
            } => (self.facts(callee).into_iter())
                .flat_map(|cf| &cf.stores_params)
                .filter(|(stored, _)| stored == param)
                .map(|(_, attr)| attr.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The output chain an end leads to: the output call itself, or a call passing a callee's
    /// parameter that reaches one (the call, then the callee's chain).
    pub fn output_chain(
        &self,
        function: &FuncKey,
        path: &Path,
        end: &OrderEnd,
    ) -> Option<SharedChain> {
        match end {
            OrderEnd::Return | OrderEnd::ReturnItem(_) | OrderEnd::Stored { .. } => None,
            OrderEnd::Output { span, symbol } | OrderEnd::Progress { span, symbol } => {
                Some(vec![Arc::new(CallHop {
                    caller: function.clone(),
                    callee: symbol.clone(),
                    span: *span,
                    path: path.to_path_buf(),
                })])
            }
            OrderEnd::Arg {
                site,
                callee,
                param,
                handed,
            } => {
                // As where the order is taken: one element at a time reaches only a stream, a
                // picked one any output but a raised message.
                let chain = self
                    .facts(callee)?
                    .writes_params
                    .get(param)
                    .filter(|chain| {
                        let output = chain.last().map(|o| o.callee.as_str());
                        match handed {
                            Handed::Ordered => true,
                            Handed::Picked => {
                                output.is_some_and(|o| appends(o) || !is_builtin_exception(o))
                            }
                            Handed::Each => output.is_some_and(appends),
                        }
                    })?;
                let hop = Arc::new(CallHop {
                    caller: function.clone(),
                    callee: callee.fqn(),
                    span: *site,
                    path: path.to_path_buf(),
                });
                Some(std::iter::once(hop).chain(chain.iter().cloned()).collect())
            }
        }
    }
}

/// The propagated facts of `s` (the function `function` of file `path`), from its flows and
/// its callees' facts.
pub(crate) fn propagate<'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    function: &FuncKey,
    path: &Path,
    s: &mut EffectSummary,
) {
    let Some(facts) = s.set_order.as_deref() else {
        return;
    };
    let resolver = Resolver::new(summary_of);
    let carried = resolver.carried(function, path, facts);
    let mut returned = Carried::default();
    // By whose order it is, the places of returned tuples holding it (`None`: returned as a
    // whole value).
    let mut places: BTreeMap<Option<u8>, Option<u64>> = BTreeMap::new();
    let mut writes_params: BTreeMap<u8, SharedChain> = BTreeMap::new();
    let (returns_attrs, stores_params) = attr_facts(&facts.flows, &carried);
    for (flow, carries) in facts.flows.iter().zip(&carried) {
        let own = carries.origin.is_some() || !carries.attrs.is_empty();
        let whose = (own.then_some(None).into_iter()).chain(
            (0..64u8)
                .filter(|i| carries.params & (1u64 << i) != 0)
                .map(Some),
        );
        let whose: Vec<Option<u8>> = whose.collect();
        for end in &flow.ends {
            let returned_at = match end {
                OrderEnd::Return => Some(None),
                OrderEnd::ReturnItem(place) => Some(Some(1u64 << place)),
                _ => None,
            };
            if let Some(place) = returned_at {
                returned.join(carries);
                for w in &whose {
                    let kept = places.entry(*w).or_insert(place);
                    *kept = kept.zip(place).map(|(a, b)| a | b);
                }
                continue;
            }
            if carries.params == 0 {
                continue;
            }
            let Some(chain) = resolver.output_chain(function, path, end) else {
                continue;
            };
            // A warning counts only under a setting: any other output is kept first.
            let rank = |c: &SharedChain| (warns(c), c.len());
            for i in (0..64u8).filter(|i| carries.params & (1u64 << i) != 0) {
                if writes_params
                    .get(&i)
                    .is_none_or(|kept| rank(&chain) < rank(kept))
                {
                    writes_params.insert(i, chain.clone());
                }
            }
        }
    }
    let facts = s.set_order.as_deref_mut().expect("checked above");
    facts.returns = returned.origin;
    facts.returns_params = returned.params;
    facts.writes_params = writes_params;
    facts.returns_attrs = returns_attrs;
    facts.stores_params = stores_params;
    facts.returns_places = (places.into_iter())
        .filter_map(|(w, places)| Some((w, places?)))
        .collect();
}
