//! Data values (`DATA102`, `DATA103`): where a function holds a value a data loader built, and
//! the hashing, equality, and truthiness sites it reaches.
//!
//! - **Sources**: the result of a call whose catalog entry or `[[tool.heki.ecosystem]]` row
//!   says it returns a data value (`EcosystemEntry::data_value`: `json.loads`,
//!   `yaml.safe_load`, a project function), reading an attribute such a row names on an
//!   instance of its class, a value of a declared union admitting `bool` and `int` or `float`
//!   (or a sequence or set of one), the function's parameters, and the results of its project
//!   calls (resolved through the callees' facts during propagation). An attribute row of a class
//!   holds on its subclasses up to one declaring the attribute again.
//! - **Flow**: a data value passes on through copies and phis, items, subscripts, `.get()`,
//!   `.values()`, and iteration (each item of a data value is one), and a sequence built from
//!   data values holds them (a list display, `list()`, `sorted()` and the other builtins of
//!   [`HOLDING_BUILTINS`]). A tuple keeps the position of the value apart from its other items
//!   (a tuple display, the pairs of `enumerate()`, `zip()`, and `.items()`), so an unpacking takes
//!   the data value out of its own position only ([`ValueKind`]). A call of a function whose row
//!   says it keeps the kinds apart (`EcosystemEntry::data_key`) ends the flow, and so does a list
//!   or tuple display holding the value's class or its name beside it (`(type(v), v)`), and
//!   calls heki cannot resolve. A child scope the function makes (a generator expression, a
//!   comprehension before 3.12) is handed the iterable it runs on as its parameter 0 (`.0`). A
//!   generator (a generator expression, a function holding `yield`) returns what it yields. A
//!   value leaving the function (returned, passed to a project function) where its type, or the
//!   declared return type, holds no boolean and no number no longer merges ([`ValueKind::merges`]).
//! - **Sites**: a set, frozenset, or dict key holding the value (a display, `set()`,
//!   `frozenset()`, `dict()`); `==`, `!=`, `in`, and `not in` against anything but a constant
//!   that cannot merge with a boolean (`x == 200`, `x in ("a", "b")`) or a value whose type
//!   holds no boolean and no number (a `frozenset` of strings); and a truthiness test (`if v`,
//!   `not v`, `v or d`, `bool(v)`). A site whose operand an `isinstance(v, bool)` or `type(v)`
//!   test reaches on every path (a test in a dominating block) keeps the kinds apart and is no
//!   site, and so is a site whose operand's type there ([`crate::infer::Inferred::ty_in`])
//!   cannot meet the other kind or be a falsy scalar.
//!
//! Each function keeps, IR-free, the ends each source reaches ([`DataValueFacts::flows`]), each
//! with the kind of the value there relative to the value the flow starts from. Propagation
//! resolves them against the callees' facts into how the function returns data values
//! ([`DataValueFacts::returns`]), which parameters it returns and how
//! ([`DataValueFacts::returns_params`]), and which parameters reach a site in it or in a callee
//! ([`DataValueFacts::hash_params`], [`DataValueFacts::truth_params`]), each with the kinds a
//! caller's value is taken by. The rules read the same resolution ([`resolve`]).

pub mod listed;

use crate::resolver::Callee;
use crate::types::{Args, Elem, Generic, Obj, Ty, generic};
use crate::{EffectSummary, FuncKey, TypeCtx, Val};
use heki_ast::Span;
use heki_ir::walk::{Budget, Closure, Def, FnShape, KeySet, Use, Visit, reach};
use heki_ir::{
    BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, InstKind, UnaryOpKind,
};
use heki_ir::{FunctionId, IrFunction, Terminator, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Builtins whose result holds the items of their first argument.
pub const HOLDING_BUILTINS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.sorted",
    "builtins.reversed",
    "builtins.iter",
    "builtins.zip",
    "builtins.enumerate",
];

/// Builtins and methods that hash their first argument's items (`set(v)`, `dict.fromkeys(v)`).
const HASHING_BUILTINS: &[&str] = &[
    "builtins.set",
    "builtins.frozenset",
    "builtins.dict",
    "builtins.dict.fromkeys",
];

/// Methods that hash their first argument (`s.add(v)`).
const HASHING_METHODS: &[&str] = &["builtins.set.add"];

/// Methods that put an argument into the list they are called on (`out.append(v)`), with its place
/// (`out.insert(i, v)` stores `v`, not `i`).
const LIST_PUTS: &[(&str, usize)] = &[("builtins.list.append", 0), ("builtins.list.insert", 1)];

/// Methods of a data value whose result is a data value again.
const VALUE_METHODS: &[&str] = &["get", "values", "items", "copy", "pop", "setdefault"];

/// Classes holding the items a declared mixed union is the item type of.
const SEQUENCE_CLASSES: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "collections.abc.Sequence",
    "collections.abc.Iterable",
    "collections.abc.Collection",
    "typing.Sequence",
    "typing.Iterable",
    "typing.List",
];

/// What a function does with data values ([`EffectSummary::data_values`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValueFacts {
    /// The ends each source of the function reaches (local, never propagated).
    pub flows: Vec<DataFlow>,
    /// How the data values the function may return hold them (propagated through the functions
    /// returning them).
    pub returns: ValueKinds,
    /// The same for the values a row names that are not declared a container
    /// ([`DataSource::Load`]): the values `DATA103` takes (propagated).
    pub returns_loaded: ValueKinds,
    /// The parameters whose data value the function may return, each with how what it returns
    /// holds the value relative to what the caller passes (propagated).
    pub returns_params: Vec<(u8, ValueKinds)>,
    /// The parameters whose data value may reach a hashing or equality site, in the function or
    /// in a project function it hands the value to, that no own source of the function reaches,
    /// each with the kinds, relative to what the caller passes, of the values reaching one
    /// (propagated: such a site is reported where the caller hands on a value these kinds take a
    /// data value out of).
    pub hash_params: Vec<(u8, ValueKinds)>,
    /// The same for truthiness sites no row's value of the function reaches (propagated).
    pub truth_params: Vec<(u8, ValueKinds)>,
}

impl DataValueFacts {
    /// The facts with every span zeroed, for the Early Cutoff comparison: an edit that only
    /// moves code changes no fact ([`crate::EffectSummary::without_locations`]).
    pub(crate) fn without_locations(&self) -> Self {
        let zero = Span { start: 0, end: 0 };
        let mut out = self.clone();
        for flow in &mut out.flows {
            match &mut flow.source {
                DataSource::Load { span, .. }
                | DataSource::Typed { span, .. }
                | DataSource::Result { span, .. } => *span = zero,
                DataSource::Param(_) => {}
            }
            for end in &mut flow.ends {
                match end {
                    DataEnd::Return(_) => {}
                    DataEnd::Site(site) => site.span = zero,
                    DataEnd::Arg { site, .. } => *site = zero,
                }
            }
        }
        out
    }

    /// How the function returns the data value of parameter `param` ([`Self::returns_params`]).
    pub fn returns_param(&self, param: u8) -> &ValueKinds {
        of_param(&self.returns_params, param)
    }

    fn is_empty(&self) -> bool {
        let Self {
            flows,
            returns,
            returns_loaded,
            returns_params,
            hash_params,
            truth_params,
        } = self;
        flows.is_empty()
            && returns.is_empty()
            && returns_loaded.is_empty()
            && returns_params.is_empty()
            && hash_params.is_empty()
            && truth_params.is_empty()
    }
}

/// The kinds `kinds` records for parameter `param`.
fn of_param(kinds: &[(u8, ValueKinds)], param: u8) -> &ValueKinds {
    static NONE: ValueKinds = ValueKinds(Vec::new());
    (kinds.iter())
        .find_map(|(p, kinds)| (*p == param).then_some(kinds))
        .unwrap_or(&NONE)
}

/// The ends one source of a function reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFlow {
    pub source: DataSource,
    pub ends: Vec<DataEnd>,
}

/// What a flow starts from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DataSource {
    /// A call or an attribute read a catalog or project row names (`symbol`) gives a data value
    /// here. `container`: the attribute's declared type is a container (`list[Any]`), so a
    /// truthiness test of it tests emptiness.
    Load {
        span: Span,
        symbol: String,
        container: bool,
    },
    /// A value of a declared union admitting `bool` and a number (`bool | int | str`), or a
    /// sequence or set of one (`holder`).
    Typed { span: Span, holder: bool },
    /// What the caller passes for this parameter.
    Param(u8),
    /// What the project call at `span` returns, one of `callees` running there.
    Result { span: Span, callees: Vec<FuncKey> },
}

impl DataSource {
    /// Whether the source gives a data value whatever the callers and callees do.
    pub fn is_own(&self) -> bool {
        matches!(self, Self::Load { .. } | Self::Typed { .. })
    }

    /// The functions whose result the source is.
    pub fn callees(&self) -> &[FuncKey] {
        match self {
            Self::Result { callees, .. } => callees,
            _ => &[],
        }
    }

    /// Whether the source is a value a row names that is not declared a container: the values
    /// whose truthiness `DATA103` judges.
    pub fn is_loaded(&self) -> bool {
        matches!(
            self,
            Self::Load {
                container: false,
                ..
            }
        )
    }
}

/// Where a flow ends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DataEnd {
    /// The function returns it, of this kind.
    Return(ValueKind),
    /// A hashing, equality, or truthiness site.
    Site(DataSite),
    /// It is argument `param` of `callee` at the project call at `site`, as a value of this kind.
    Arg {
        site: Span,
        callee: FuncKey,
        param: u8,
        value: ValueKind,
    },
}

/// A site a data value reaches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DataSite {
    pub span: Span,
    pub kind: SiteKind,
    /// The kind of the value reaching it.
    pub value: ValueKind,
}

/// What a value of a flow takes out of the value the flow starts from (its source).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taken {
    /// The source itself: what the caller passes for a parameter, what a project call returns.
    Source,
    /// A data value, whatever the source holds: what a row names, an item of a data value.
    Value,
    /// An item of the source: iteration, `next()`, a subscript by a key.
    Item,
    /// The item at a position of the source (`source[1]`, an unpacking).
    At(u8),
    /// The item at a position of an item of the source (`for key, value in source`).
    ItemAt(u8),
}

impl Taken {
    /// An item of what `self` takes. Deeper than one item and one position, any data value.
    fn item(self) -> Taken {
        match self {
            Self::Source => Self::Item,
            _ => Self::Value,
        }
    }

    fn at(self, position: u8) -> Taken {
        match self {
            Self::Source => Self::At(position),
            Self::Item => Self::ItemAt(position),
            _ => Self::Value,
        }
    }
}

/// What is built of the value a flow takes ([`Taken`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Built {
    /// Nothing: the value itself.
    Bare,
    /// A sequence, set, or mapping holding it among its items.
    Seq,
    /// A tuple holding it at one position, its other items no data values.
    Tuple(u8),
    /// A sequence of such tuples (`enumerate(v)`, `zip(a, v)`, `v.items()`).
    Tuples(u8),
}

/// The positions of a tuple kept apart. A value at a later position counts as any item of the
/// tuple, and an item taken from a later one as any item.
const POSITIONS: u8 = 4;

/// The kind of a value of a flow, relative to the value the flow starts from: what it takes out
/// of that value and what it builds of it, whether it came out of a call heki cannot resolve,
/// handed a data value (the call may return something else), and whether it may still be a
/// boolean or a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ValueKind {
    pub taken: Taken,
    pub built: Built,
    pub opened: bool,
    /// False once the value left a function (a return, an argument of a project call) where its
    /// type, or the function's declared return type, holds no boolean and no number
    /// (`str | None`): only a truthiness test still applies to it.
    pub merges: bool,
}

impl ValueKind {
    const VALUE: ValueKind = ValueKind {
        taken: Taken::Value,
        built: Built::Bare,
        opened: false,
        merges: true,
    };

    /// The value the flow starts from, as the caller or the callee gives it.
    pub const SOURCE: ValueKind = ValueKind {
        taken: Taken::Source,
        ..Self::VALUE
    };

    /// A value of a declared type: a sequence of data values (`holder`) or one.
    fn held(holder: bool) -> ValueKind {
        if holder {
            Self::VALUE.holding()
        } else {
            Self::VALUE
        }
    }

    /// Whether it is built of data values (a sequence, a tuple), not one.
    pub fn is_holder(self) -> bool {
        self.built != Built::Bare
    }

    /// An item of the value: iteration, `next()`, a subscript by a key. An item of a tuple may be
    /// the one holding the data value.
    fn item(self) -> ValueKind {
        let built = match self.built {
            Built::Bare => {
                return ValueKind {
                    taken: self.taken.item(),
                    ..self
                };
            }
            Built::Seq | Built::Tuple(_) => Built::Bare,
            Built::Tuples(k) => Built::Tuple(k),
        };
        ValueKind { built, ..self }
    }

    /// The item at `position` (`v[1]`, an unpacking): `None` when the value is a tuple holding
    /// the data value at another position.
    fn at(self, position: u8) -> Option<ValueKind> {
        if position >= POSITIONS {
            return Some(self.item());
        }
        let built = match self.built {
            Built::Bare => {
                return Some(ValueKind {
                    taken: self.taken.at(position),
                    ..self
                });
            }
            Built::Tuple(k) if k != position => return None,
            Built::Seq | Built::Tuple(_) => Built::Bare,
            Built::Tuples(k) => Built::Tuple(k),
        };
        Some(ValueKind { built, ..self })
    }

    /// A sequence holding the value among its items.
    fn holding(self) -> ValueKind {
        let built = match self.built {
            Built::Tuple(k) => Built::Tuples(k),
            _ => Built::Seq,
        };
        ValueKind { built, ..self }
    }

    /// A tuple holding the value at `position`. What the value holds itself counts as the data
    /// value there.
    fn in_tuple(self, position: u8) -> ValueKind {
        if position >= POSITIONS {
            return self.holding();
        }
        ValueKind {
            built: Built::Tuple(position),
            ..self
        }
    }

    /// The kind of a value that a flow starting from a value of kind `self` reaches as
    /// `reached`: what `reached` takes out of its source, taken out of `self`, built as `reached`
    /// builds it. `None` when that takes a position of a tuple other than the one holding the
    /// data value: the flow carries no data value there.
    pub fn then(self, reached: ValueKind) -> Option<ValueKind> {
        let taken = match reached.taken {
            Taken::Source => self,
            Taken::Value => ValueKind {
                taken: Taken::Value,
                built: Built::Bare,
                ..self
            },
            Taken::Item => self.item(),
            Taken::At(j) => self.at(j)?,
            Taken::ItemAt(j) => self.item().at(j)?,
        };
        let built = match reached.built {
            Built::Bare => taken,
            Built::Seq => taken.holding(),
            Built::Tuple(j) => taken.in_tuple(j),
            Built::Tuples(j) => taken.in_tuple(j).holding(),
        };
        Some(ValueKind {
            opened: built.opened || reached.opened,
            merges: built.merges && reached.merges,
            ..built
        })
    }

    /// Whether a truthiness test of it tests a data value, not a sequence built of them.
    fn is_value(self) -> bool {
        self.built == Built::Bare
    }

    /// [`Self::is_value`], and not the result of a call that may return something else.
    fn tests_a_value(self) -> bool {
        self.is_value() && !self.opened
    }
}

/// A set of [`ValueKind`]s, sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ValueKinds(Vec<ValueKind>);

impl ValueKinds {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn insert(&mut self, kind: ValueKind) {
        if let Err(i) = self.0.binary_search(&kind) {
            self.0.insert(i, kind);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = ValueKind> + '_ {
        self.0.iter().copied()
    }
}

impl FromIterator<ValueKind> for ValueKinds {
    fn from_iter<I: IntoIterator<Item = ValueKind>>(kinds: I) -> Self {
        let mut out = ValueKinds::default();
        for kind in kinds {
            out.insert(kind);
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteKind {
    /// A set, frozenset, or dict key holds it.
    Hashed,
    /// `==`, `!=`, `in`, or `not in` compares it with a value that may merge with it.
    Compared {
        /// The other side is `True`, `False`, `0`, `1`, `0.0`, or `1.0` (or a display of them).
        literal: bool,
    },
    /// A truthiness test.
    Truth,
}

/// What a site's value meets: a value of the kinds `kinds`, compared with the value itself or,
/// for the right side of `in`, with its items.
#[derive(Clone, Copy)]
struct Meets {
    kinds: JsonKinds,
    items: bool,
}

impl Meets {
    const ANY: Meets = Meets {
        kinds: JsonKinds::ANY,
        items: false,
    };
}

/// What a value of a type may be among the JSON values that merge: a boolean, a number (`1` and
/// `True` merge), and a falsy scalar (`false`, `0`, `""`, which a truthiness test reads as
/// absent). A container is none of them, but its items may be the first two. A value of no known
/// type, or of a class heki does not list here (`int`, which `bool` derives from, `object`), may
/// be each, and so may an item that is a container again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JsonKinds {
    boolean: bool,
    number: bool,
    falsy: bool,
}

impl JsonKinds {
    const ANY: JsonKinds = JsonKinds {
        boolean: true,
        number: true,
        falsy: true,
    };
    const NONE: JsonKinds = JsonKinds {
        boolean: false,
        number: false,
        falsy: false,
    };

    fn of(t: Option<&Ty>) -> JsonKinds {
        Self::of_members(t, Self::of_instance)
    }

    /// What any instance of `t` may be, each by `kinds`.
    fn of_members(t: Option<&Ty>, kinds: impl Fn(&Obj) -> JsonKinds) -> JsonKinds {
        match t {
            Some(t @ (Ty::Inst(_) | Ty::Union(_))) => {
                (t.members().iter()).map(kinds).fold(Self::NONE, Self::or)
            }
            _ => Self::ANY,
        }
    }

    fn of_instance(o: &Obj) -> JsonKinds {
        if let Some(kinds) = Self::of_scalar(o) {
            return kinds;
        }
        let container = matches!(
            generic(&o.class),
            Some(
                Generic::Items | Generic::Map | Generic::Pairs | Generic::Counter | Generic::Tuple
            )
        );
        if !container {
            return Self::ANY;
        }
        let items = |e: &Elem| match e {
            Elem::Of(t) => Self::of_members(Some(t), |o| Self::of_scalar(o).unwrap_or(Self::ANY)),
            _ => Self::ANY,
        };
        let held = match &o.args {
            Args::Items(e) => items(e),
            Args::Map(k, v) => items(k).or(items(v)),
            Args::Tuple(es) => es.iter().map(items).fold(Self::NONE, Self::or),
            _ => Self::ANY,
        };
        JsonKinds {
            falsy: false,
            ..held
        }
    }

    /// What an instance of a scalar class may be, `None` for another class.
    fn of_scalar(o: &Obj) -> Option<JsonKinds> {
        let scalar = |boolean, number| JsonKinds {
            boolean,
            number,
            falsy: true,
        };
        match o.class.as_str() {
            "builtins.str" | "builtins.bytes" | "builtins.bytearray" => Some(scalar(false, false)),
            "builtins.NoneType" => Some(Self::NONE),
            "builtins.bool" => Some(scalar(true, false)),
            "builtins.float" | "builtins.complex" => Some(scalar(false, true)),
            _ => None,
        }
    }

    /// Whether a value of these kinds may equal one of `other` of the other kind: a boolean and
    /// a number.
    fn merges_with(self, other: JsonKinds) -> bool {
        (self.boolean && other.number) || (self.number && other.boolean)
    }

    /// Whether a value of these kinds may be a boolean or a number.
    fn mixes(self) -> bool {
        self.boolean || self.number
    }

    fn or(self, other: JsonKinds) -> JsonKinds {
        JsonKinds {
            boolean: self.boolean || other.boolean,
            number: self.number || other.number,
            falsy: self.falsy || other.falsy,
        }
    }
}

// ----------------------------------------------------------------------------- local facts

/// A project call of the function: where it is, what it defines, and how it binds each
/// candidate's parameters.
pub(crate) struct DataCall<'c> {
    pub at: (BlockId, usize),
    pub dst: VarId,
    pub span: Span,
    pub candidates: &'c [(FuncKey, Vec<(u8, VarId)>)],
}

/// What the summary of a function knows of it that its data value flow reads.
pub(crate) struct LocalInput<'f, 'c> {
    pub f: &'f IrFunction,
    pub shape: &'c FnShape<'f>,
    pub cx: &'c TypeCtx<'f>,
    pub types: &'c FxHashMap<VarId, Val>,
    pub inferred: &'c crate::infer::Inferred,
    pub callees: &'c FxHashMap<(BlockId, usize), Callee>,
    /// The classes the second argument of each `isinstance` call names, by that argument.
    pub isinstance_classes: &'c FxHashMap<VarId, Vec<String>>,
}

/// A value of the flow with how it holds data values.
type Node = (VarId, ValueKind);

/// What one use of a value does with it.
enum Step {
    To(VarId, ValueKind),
    End(DataEnd),
}

/// The local facts of `f` ([`DataValueFacts::flows`]); `None` when no source reaches an end.
pub(crate) fn local_facts(
    input: LocalInput<'_, '_>,
    calls: &[DataCall<'_>],
) -> Option<Box<DataValueFacts>> {
    let budget = Budget::of_function("data value flow", input.f);
    let flow = LocalFlow {
        input,
        calls: calls.iter().map(|c| (c.at, c)).collect(),
        kind_tests: Vec::new(),
        tagged: FxHashSet::default(),
        returns_merging: true,
    };
    let flow = LocalFlow {
        kind_tests: flow.kind_tests(),
        tagged: flow.tagged_displays(),
        returns_merging: flow.declared_return_merges(),
        ..flow
    };
    let mut sources = flow.sources();
    // A `functools` cache that does not key by type hashes every argument of a call.
    let cached = crate::readonly::untyped_cache(&flow.input.f.decorators, flow.input.cx.module);
    // A function keeping the kinds apart returns no data value, whatever its body holds.
    for c in calls
        .iter()
        .filter(|c| !flow.called_rows(c.at).iter().any(|(_, e)| e.data_key))
    {
        sources.push((
            DataSource::Result {
                span: c.span,
                callees: c.candidates.iter().map(|(k, _)| k.clone()).collect(),
            },
            c.dst,
            ValueKind::SOURCE,
        ));
    }
    let mut ends_of: Vec<DataEnd> = Vec::new();
    let mut end_ids: FxHashMap<DataEnd, usize> = FxHashMap::default();
    let next_of: std::cell::RefCell<FxHashMap<Node, Vec<Node>>> = std::cell::RefCell::default();
    let closure: Closure<(VarId, ValueKind), KeySet<usize>> = Closure::new();
    let mut flows: Vec<DataFlow> = Vec::new();
    for (source, v, kind) in sources {
        let reached = closure.ask(
            &budget,
            (v, kind),
            |node| {
                let (own, next) = flow.data_node(node, &mut ends_of, &mut end_ids);
                next_of.borrow_mut().insert(node, next);
                own
            },
            |node, out| out.extend(next_of.borrow_mut().remove(&node).into_iter().flatten()),
        );
        // Past the budget nothing is decided: the function keeps no facts (below).
        let reached = reached.open_means(std::rc::Rc::default());
        let mut ends: Vec<DataEnd> = reached.iter().map(|i| ends_of[*i].clone()).collect();
        if cached && !kind.is_holder() && flow.input.f.params.iter().any(|p| p.var == v) {
            ends.push(DataEnd::Site(DataSite {
                span: flow.input.f.span,
                kind: SiteKind::Hashed,
                value: kind,
            }));
        }
        if ends.is_empty() {
            continue;
        }
        ends.sort();
        flows.push(DataFlow { source, ends });
    }
    let facts = DataValueFacts {
        flows,
        ..DataValueFacts::default()
    };
    (!facts.is_empty() && !budget.spent()).then(|| Box::new(facts))
}

/// The tables one function's data value flow reads.
struct LocalFlow<'f, 'c> {
    input: LocalInput<'f, 'c>,
    calls: FxHashMap<(BlockId, usize), &'c DataCall<'c>>,
    /// The values an `isinstance(v, bool)` or `type(v)` test reads, by their copy root, with
    /// where the test is (`None`: on entry to the block, see [`LocalFlow::kind_tests`]).
    kind_tests: Vec<(VarId, BlockId, Option<usize>)>,
    /// Each list or tuple display with the copy root of a value whose class or class name it
    /// holds (`(type(v), v)`).
    tagged: FxHashSet<(VarId, VarId)>,
    /// What the function's return annotation declares may be a boolean or a number.
    returns_merging: bool,
}

impl<'f, 'c> LocalFlow<'f, 'c> {
    fn inst_kind(&self, at: (BlockId, usize)) -> &'f InstKind {
        &self.input.f.block(at.0).insts[at.1].kind
    }

    fn defining(&self, v: VarId) -> Option<(BlockId, usize)> {
        match self.input.shape.def(v) {
            Def::Inst(b, i) => Some((b, i as usize)),
            _ => None,
        }
    }

    /// The builtin or library function the call at `at` calls.
    fn external(&self, at: (BlockId, usize)) -> Option<&'c str> {
        match self.input.callees.get(&at) {
            Some(Callee::External(symbol)) => Some(symbol),
            _ => None,
        }
    }

    /// The catalog or project row of each function the call at `at` may call.
    fn called_rows(&self, at: (BlockId, usize)) -> Vec<(String, &'f heki_kb::EcosystemEntry)> {
        let symbols: Vec<String> = match self.input.callees.get(&at) {
            Some(Callee::External(symbol)) => vec![symbol.clone()],
            Some(Callee::Project(keys, _)) => keys.iter().map(FuncKey::fqn).collect(),
            _ => Vec::new(),
        };
        (symbols.into_iter())
            .filter_map(|s| self.input.cx.catalog(&s).map(|e| (s, e)))
            .collect()
    }

    /// The class of the instance `v` holds, when heki knows exactly one.
    fn class_of(&self, v: VarId) -> Option<String> {
        match self.input.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.clone()),
            _ => match self.input.inferred.ty(v) {
                Some(Ty::Inst(obj)) => Some(obj.class.clone()),
                _ => None,
            },
        }
    }

    /// The tests of a value's kind: `isinstance(v, bool)` (or a tuple naming `bool`) and
    /// `type(v)` compared with `is` or `==`. A comparison of two values' types
    /// (`type(a) is type(b)`, testing both) counts where it is true, and one with `is not` or `!=`
    /// where it is false: on entry to the block its branch takes then (`None`), as in
    /// `type(v) is not int or v != 1`.
    fn kind_tests(&self) -> Vec<(VarId, BlockId, Option<usize>)> {
        let mut out = Vec::new();
        for bb in &self.input.f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let mut at = (bb.id, Some(i));
                let tested = match &inst.kind {
                    InstKind::Call { args, .. }
                        if args.len() == 2
                            && self.external((bb.id, i)) == Some("builtins.isinstance")
                            && (self.input.isinstance_classes.get(&args[1]))
                                .is_some_and(|c| c.iter().any(|c| c == "builtins.bool")) =>
                    {
                        [Some(args[0]), None]
                    }
                    InstKind::Compare { dst, op, lhs, rhs } => {
                        let tested = [self.type_of_call(*lhs), self.type_of_call(*rhs)];
                        let holds = match op {
                            CompareOpKind::IsNot | CompareOpKind::NotEq => Some(false),
                            CompareOpKind::Is | CompareOpKind::Eq
                                if tested.iter().all(Option::is_some) =>
                            {
                                Some(true)
                            }
                            CompareOpKind::Is | CompareOpKind::Eq => None,
                            _ => continue,
                        };
                        match (holds, &bb.terminator) {
                            (None, _) => tested,
                            (
                                Some(holds),
                                Terminator::Branch {
                                    cond,
                                    then_bb,
                                    else_bb,
                                },
                            ) if cond == dst => {
                                let entry = if holds { *then_bb } else { *else_bb };
                                if self.input.shape.preds(entry) != [bb.id] {
                                    continue;
                                }
                                at = (entry, None);
                                tested
                            }
                            (Some(_), _) => continue,
                        }
                    }
                    _ => [None, None],
                };
                for v in tested.into_iter().flatten() {
                    out.push((self.input.shape.copy_root(v), at.0, at.1));
                }
            }
        }
        out
    }

    /// The value `type(v)` defining `t` reads.
    fn type_of_call(&self, t: VarId) -> Option<VarId> {
        let at = self.defining(t)?;
        match self.inst_kind(at) {
            InstKind::Call { args, .. }
                if args.len() == 1 && self.external(at) == Some("builtins.type") =>
            {
                Some(args[0])
            }
            _ => None,
        }
    }

    /// Whether the site at `at` cannot merge the kinds of `v`, where it (or its items, for the
    /// right side of `in`) meets a value of the kinds `meets` (any for a set, a dict key, or a
    /// cache). A kind test of `v` says nothing of its items. The type `v` has there
    /// ([`crate::infer::Inferred::ty_in`], narrowed by `isinstance`, class, sequence, and mapping
    /// patterns) decides it: a boolean meeting no number and a number meeting no boolean never
    /// merge, and a truthiness test needs a falsy scalar. A test of the value's kind on every path
    /// keeps the kinds apart too.
    fn kept_apart(&self, v: VarId, at: (BlockId, usize), site: SiteKind, meets: Meets) -> bool {
        let kinds = JsonKinds::of(self.input.inferred.ty_in(at.0, v));
        let merges = match site {
            SiteKind::Truth => kinds.falsy,
            SiteKind::Hashed | SiteKind::Compared { .. } => kinds.merges_with(meets.kinds),
        };
        !merges || (!meets.items && self.kind_tested(v, at))
    }

    /// The list and tuple displays holding the class of a value or its name
    /// ([`LocalFlow::tagged`]).
    fn tagged_displays(&self) -> FxHashSet<(VarId, VarId)> {
        let mut out = FxHashSet::default();
        for inst in self.input.f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::List | BuiltinKind::Tuple,
                elems,
            } = &inst.kind
            {
                for x in elems.iter().filter_map(|e| self.class_named_by(*e)) {
                    out.insert((*dst, self.input.shape.copy_root(x)));
                }
            }
        }
        out
    }

    /// The value whose class `t` holds (`type(v)`), or whose class name (`type(v).__name__`,
    /// `type(v).__qualname__`): `bool` and `int` tell apart.
    fn class_named_by(&self, t: VarId) -> Option<VarId> {
        let class = match self.defining(t).map(|at| self.inst_kind(at)) {
            Some(InstKind::AttrLoad { obj, attr, .. })
                if matches!(attr.as_str(), "__name__" | "__qualname__") =>
            {
                *obj
            }
            _ => t,
        };
        self.type_of_call(class)
    }

    /// Whether a test of `v`'s kind runs on every path to the site at `at` (an instruction
    /// index, or `usize::MAX` for the block's terminator).
    fn kind_tested(&self, v: VarId, at: (BlockId, usize)) -> bool {
        let root = self.input.shape.copy_root(v);
        let dominators = self.input.shape.dominators();
        (self.kind_tests.iter()).any(|&(tested, b, i)| {
            tested == root
                && if b == at.0 {
                    i.is_none_or(|i| i < at.1)
                } else {
                    dominators.dominates(b, at.0)
                }
        })
    }

    /// The function's sources of data values: rows naming its calls and attribute reads, and
    /// values and parameters of a declared mixed union.
    fn sources(&self) -> Vec<(DataSource, VarId, ValueKind)> {
        let f = self.input.f;
        let mut out = Vec::new();
        // A child scope (a generator expression, a comprehension before 3.12) has no parameters:
        // it receives the iterable its creator hands it as `.0`, parameter 0 of its flow
        // ([`LocalFlow::inst_use`]).
        if self.handed_its_iterable(f)
            && let Some(i) = f.var_names.iter().position(|n| n.as_deref() == Some(".0"))
        {
            out.push((DataSource::Param(0), VarId(i as u32), ValueKind::SOURCE));
        }
        for (i, p) in f.params.iter().enumerate().take(64) {
            out.push((DataSource::Param(i as u8), p.var, ValueKind::SOURCE));
            if let Some(holder) = self.mixed_union(p.var) {
                let kind = ValueKind::held(holder);
                out.push((
                    DataSource::Typed {
                        span: f.span,
                        holder,
                    },
                    p.var,
                    kind,
                ));
            }
        }
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                let at = (bb.id, i);
                match &inst.kind {
                    InstKind::Call { dst, .. } | InstKind::MethodCall { dst, .. } => {
                        if let Some((symbol, _)) =
                            (self.called_rows(at).into_iter()).find(|(_, e)| e.data_value.is_some())
                        {
                            out.push((
                                DataSource::Load {
                                    span: inst.span,
                                    symbol,
                                    container: false,
                                },
                                *dst,
                                ValueKind::VALUE,
                            ));
                        }
                    }
                    // A generator expression gives back what it yields, as a call of its scope
                    // gives back what the scope returns.
                    InstKind::MakeGenExpr {
                        dst,
                        func_id: Some(child),
                        ..
                    } if self.handed_its_iterable(self.input.cx.ir().function(*child)) => {
                        let callees = vec![self.child_key(*child)];
                        let span = inst.span;
                        out.push((
                            DataSource::Result { span, callees },
                            *dst,
                            ValueKind::SOURCE,
                        ));
                    }
                    InstKind::AttrLoad { dst, obj, attr } => {
                        let symbol =
                            (self.class_of(*obj)).and_then(|c| self.attribute_row(&c, attr));
                        if let Some(symbol) = symbol {
                            let container = self.declared_container(*dst);
                            out.push((
                                DataSource::Load {
                                    span: inst.span,
                                    symbol,
                                    container,
                                },
                                *dst,
                                ValueKind::VALUE,
                            ));
                        } else if let Some(holder) = self.mixed_union(*dst) {
                            let kind = ValueKind::held(holder);
                            out.push((
                                DataSource::Typed {
                                    span: inst.span,
                                    holder,
                                },
                                *dst,
                                kind,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// The row saying that reading `attr` on an instance of `class` gives a data value: the row
    /// of the first class along the MRO that has one or declares the attribute (an annotation, a
    /// binding in its body, a store through its instances), as that declaration types the read.
    /// A subclass takes the row of the declared class; one declaring the attribute again does not.
    fn attribute_row(&self, class: &str, attr: &str) -> Option<String> {
        let row = |c: &str| {
            let symbol = format!("{c}.{attr}");
            (self.input.cx.catalog(&symbol))
                .is_some_and(|e| e.data_value.is_some())
                .then_some(symbol)
        };
        let project = self.input.cx.project;
        // The class as the value's type names it first, then its MRO (canonical names).
        for c in std::iter::once(class.to_owned()).chain(project.mro_of(class)) {
            if let Some(symbol) = row(&c) {
                return Some(symbol);
            }
            if project.class_decl(&c).is_some_and(|d| {
                d.attr_types.contains_key(attr)
                    || d.body_binds(attr)
                    || d.attr_stores.iter().any(|(a, _)| &**a == attr)
            }) {
                return None;
            }
        }
        None
    }

    /// Whether the declared type of `v` is a container: a truthiness test of it tests emptiness.
    fn declared_container(&self, v: VarId) -> bool {
        matches!(self.input.inferred.ty(v), Some(Ty::Inst(obj))
            if matches!(obj.args, Args::Items(_) | Args::Map(..) | Args::Tuple(_)))
    }

    /// `Some(false)` when `v` is declared a union admitting `bool` and `int` or `float`,
    /// `Some(true)` when it is declared a sequence or set of one.
    fn mixed_union(&self, v: VarId) -> Option<bool> {
        let mixed = |t: &Ty| match t {
            Ty::Union(members) => {
                let has = |c: &str| members.iter().any(|m| m.class == c);
                has("builtins.bool") && (has("builtins.int") || has("builtins.float"))
            }
            _ => false,
        };
        match self.input.inferred.ty(v)? {
            t if mixed(t) => Some(false),
            Ty::Inst(obj) if SEQUENCE_CLASSES.contains(&obj.class.as_str()) => match &obj.args {
                Args::Items(item) if matches!(&**item, Elem::Of(t) if mixed(t)) => Some(true),
                _ => None,
            },
            _ => None,
        }
    }

    fn data_node(
        &self,
        (v, kind): (VarId, ValueKind),
        ends_of: &mut Vec<DataEnd>,
        end_ids: &mut FxHashMap<DataEnd, usize>,
    ) -> (KeySet<usize>, Vec<(VarId, ValueKind)>) {
        let mut own = KeySet::new();
        let mut next = Vec::new();
        for u in self.input.shape.readers(v) {
            let mut steps = Vec::new();
            match *u {
                Use::Phi(b, i) => {
                    steps.push(Step::To(self.input.f.block(b).phis[i as usize].dst, kind));
                }
                Use::Terminator(b) => self.terminator_use(b, v, kind, &mut steps),
                Use::Inst(b, i) => self.inst_use((b, i as usize), v, kind, &mut steps),
            }
            for step in steps {
                match step {
                    Step::To(w, k) => next.push((w, k)),
                    Step::End(end) => {
                        let id = *end_ids.entry(end.clone()).or_insert_with(|| {
                            ends_of.push(end);
                            ends_of.len() - 1
                        });
                        own.insert(id);
                    }
                }
            }
        }
        (own, next)
    }

    fn site(
        &self,
        v: VarId,
        at: (BlockId, usize),
        span: Span,
        site: SiteKind,
        kind: ValueKind,
    ) -> Option<Step> {
        self.site_meeting(v, at, span, site, kind, Meets::ANY)
    }

    /// [`Self::site`] where the value meets one of the kinds `meets`.
    fn site_meeting(
        &self,
        v: VarId,
        at: (BlockId, usize),
        span: Span,
        site: SiteKind,
        kind: ValueKind,
        meets: Meets,
    ) -> Option<Step> {
        (!self.kept_apart(v, at, site, meets)).then_some({
            Step::End(DataEnd::Site(DataSite {
                span,
                kind: site,
                value: kind,
            }))
        })
    }

    fn terminator_use(&self, b: BlockId, v: VarId, kind: ValueKind, out: &mut Vec<Step>) {
        let block = self.input.f.block(b);
        match block.terminator {
            Terminator::Return(Some(r)) if r == v => out.push(self.returned(v, b, kind)),
            // A loop's header branches on the item `IterNext` defines: whether one is left, not
            // its truthiness.
            Terminator::Branch { cond, .. }
                if cond == v
                    && kind.tests_a_value()
                    && !(self.defining(cond)).is_some_and(|at| {
                        matches!(self.inst_kind(at), InstKind::IterNext { .. })
                    }) =>
            {
                let span = block.term_span.unwrap_or(self.input.f.span);
                out.extend(self.site(v, (b, usize::MAX), span, SiteKind::Truth, kind));
            }
            _ => {}
        }
    }

    /// Whether the child scope `f` (a generator expression, a comprehension before 3.12) is
    /// handed the iterable its creator runs it on: when no other scope of the module has its
    /// qualname. Two generator expressions of one function share one summary, which would give
    /// either one the other's flows.
    fn handed_its_iterable(&self, f: &IrFunction) -> bool {
        f.passed_from.is_some()
            && !(self.input.cx).defined_more_than_once(crate::resolver::func_qualname(f))
    }

    /// The key of the child scope `child` of the module.
    fn child_key(&self, child: FunctionId) -> FuncKey {
        self.key_of(self.input.cx.ir().function(child))
    }

    /// The key of the function `f` of the module.
    fn key_of(&self, f: &IrFunction) -> FuncKey {
        FuncKey {
            module: self.input.cx.module_name().to_owned(),
            qualname: crate::resolver::func_qualname(f).to_owned(),
        }
    }

    /// Whether the function's return annotation, if any, admits a boolean or a number.
    fn declared_return_merges(&self) -> bool {
        let project = self.input.cx.project;
        let declared = (project.function_decl(&self.key_of(self.input.f)))
            .and_then(|d| d.return_type.as_ref())
            .and_then(|t| project.declared_ty(t));
        JsonKinds::of(declared.as_ref()).mixes()
    }

    /// `v` of kind `kind` leaving the function at block `b`, where its type
    /// ([`crate::infer::Inferred::ty_in`]) may hold no boolean and no number: then it no longer
    /// merges, for the callers and callees that read it.
    fn leaving(&self, v: VarId, b: BlockId, kind: ValueKind) -> ValueKind {
        ValueKind {
            merges: kind.merges && JsonKinds::of(self.input.inferred.ty_in(b, v)).mixes(),
            ..kind
        }
    }

    /// The function returns `v` (at block `b`) as a value of kind `kind`, which no longer merges
    /// where the return annotation admits no boolean and no number either.
    fn returned(&self, v: VarId, b: BlockId, kind: ValueKind) -> Step {
        let kind = self.leaving(v, b, kind);
        Step::End(DataEnd::Return(ValueKind {
            merges: kind.merges && self.returns_merging,
            ..kind
        }))
    }

    /// The kinds a list or tuple display has where its elements `elems` hold `v`, of kind `kind`:
    /// a tuple keeps the position of each element before a starred one, and a starred element
    /// puts its items in the display.
    fn displayed(&self, elems: &[VarId], tuple: bool, v: VarId, kind: ValueKind) -> Vec<ValueKind> {
        let starred = |e: VarId| self.input.f.var_name(e) == Some(heki_ir::UNPACKED);
        if starred(v) {
            return vec![kind.item().holding()];
        }
        // Only the positions a tuple keeps apart need the elements before them. Past them the
        // value is one of the display's items, without a look at the other elements: a display
        // of thousands of values costs one step per value.
        let kept = if tuple {
            elems.len().min(usize::from(POSITIONS))
        } else {
            0
        };
        let first_star = (elems[..kept].iter())
            .position(|e| starred(*e))
            .unwrap_or(kept);
        let mut out: Vec<ValueKind> = (0..first_star)
            .filter(|i| elems[*i] == v)
            .filter_map(|i| u8::try_from(i).ok().map(|at| kind.in_tuple(at)))
            .collect();
        if out.is_empty() || elems[first_star..].contains(&v) {
            out.push(kind.holding());
        }
        out
    }

    /// The position a subscript's index names: a constant `int` from 0 on.
    fn position(&self, index: VarId) -> Option<u8> {
        match self.defining(index).map(|at| self.inst_kind(at)) {
            Some(InstKind::Const {
                literal: ConstLiteral::Int(n),
                ..
            }) => u8::try_from(*n).ok(),
            _ => None,
        }
    }

    /// Whether the function is a child scope sharing its summary with another of its qualname:
    /// what it returns is not followed out of it (its creator takes it to give back the items
    /// of what it is handed).
    fn shares_its_summary(&self) -> bool {
        let f = self.input.f;
        f.passed_from.is_some() && !self.handed_its_iterable(f)
    }

    /// What the instruction at `at` does with the data value (or holder) `v`.
    fn inst_use(&self, at: (BlockId, usize), v: VarId, kind: ValueKind, out: &mut Vec<Step>) {
        let inst = &self.input.f.block(at.0).insts[at.1];
        let span = inst.span;
        match &inst.kind {
            // A child scope the function makes (a generator expression, a comprehension before
            // 3.12) runs the code written here on the iterable it is handed: its parameter 0. One
            // sharing its summary with another is taken to give back the items of the iterable,
            // as a comprehension selecting them does.
            make if let Some((child, iterable)) = heki_ir::passed_iterable(make)
                && iterable == v =>
            {
                if self.handed_its_iterable(self.input.cx.ir().function(child)) {
                    out.push(Step::End(DataEnd::Arg {
                        site: self.calls.get(&at).map_or(span, |c| c.span),
                        callee: self.child_key(child),
                        param: 0,
                        value: self.leaving(v, at.0, kind),
                    }));
                } else {
                    out.extend(make.dst().map(|dst| Step::To(dst, kind.item().holding())));
                }
            }
            InstKind::Copy { dst, .. } => out.push(Step::To(*dst, kind)),
            // A generator returns what it yields, held as a list holds its items, and what it
            // yields from: a generator expression only when its summary is its own.
            InstKind::Yield { value: Some(x), .. } if *x == v && !self.shares_its_summary() => {
                out.push(self.returned(v, at.0, kind.holding()));
            }
            InstKind::YieldFrom { value, .. } if *value == v && !self.shares_its_summary() => {
                out.push(self.returned(v, at.0, kind));
            }
            // A constant position takes that item of a tuple, nothing of a tuple holding the data
            // value at another position.
            InstKind::SubscriptLoad {
                dst,
                obj,
                index,
                is_slice,
                ..
            } if *obj == v => {
                // A slice (`v[1:]`) holds items of `v`, at positions no longer known.
                let item = match self.position(*index) {
                    _ if *is_slice => Some(kind.item().holding()),
                    Some(position) => kind.at(position),
                    None => Some(kind.item()),
                };
                out.extend(item.map(|k| Step::To(*dst, k)));
            }
            InstKind::SubscriptLoad { index, .. } | InstKind::SubscriptStore { index, .. }
                if *index == v =>
            {
                out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
            }
            InstKind::MakeIter { dst, iterable, .. } if *iterable == v => {
                for r in self.input.shape.readers(*dst) {
                    if let Use::Inst(b, i) = *r
                        && let InstKind::IterNext { dst, .. } = self.inst_kind((b, i as usize))
                    {
                        out.push(Step::To(*dst, kind.item()));
                    }
                }
            }
            // A display holding the value's class or its name beside it (`(type(v), v)`,
            // `(type(v).__name__, v)`) keeps the kinds apart, as a `data-key` function does.
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::List | BuiltinKind::Tuple,
                ..
            } if (self.tagged).contains(&(*dst, self.input.shape.copy_root(v))) => {}
            InstKind::AllocBuiltin {
                dst,
                kind: display,
                elems,
            } if matches!(display, BuiltinKind::List | BuiltinKind::Tuple) => {
                let tuple = matches!(display, BuiltinKind::Tuple);
                for kind in self.displayed(elems, tuple, v, kind) {
                    out.push(Step::To(*dst, kind));
                }
            }
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Set,
                ..
            } => out.extend(self.site(v, at, span, SiteKind::Hashed, kind)),
            InstKind::DictLiteral { dst, entries } => {
                let entry = |want: fn(&DictEntry) -> Option<VarId>| {
                    entries.iter().any(|e| want(e) == Some(v))
                };
                if entry(|e| match e {
                    DictEntry::KeyValue { key, .. } => Some(*key),
                    DictEntry::Unpack { .. } => None,
                }) {
                    out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
                }
                if entry(|e| match e {
                    DictEntry::KeyValue { value, .. } => Some(*value),
                    DictEntry::Unpack { .. } => None,
                }) {
                    out.push(Step::To(*dst, kind.holding()));
                }
                // `{**v, "k": x}` is a copy of `v`, as `v.copy()` is.
                if entry(|e| match e {
                    DictEntry::KeyValue { .. } => None,
                    DictEntry::Unpack { dict } => Some(*dict),
                }) {
                    out.push(Step::To(*dst, kind));
                }
            }
            InstKind::Compare { op, lhs, rhs, .. } => {
                let other = if *lhs == v { *rhs } else { *lhs };
                let compared = match op {
                    CompareOpKind::Eq | CompareOpKind::NotEq => true,
                    // `x in v`: `v` holds what is compared with `x`.
                    CompareOpKind::In | CompareOpKind::NotIn => true,
                    _ => false,
                };
                let kinds = JsonKinds::of(self.input.inferred.ty_in(at.0, other));
                if compared && let Some(literal) = self.may_merge(other, kinds) {
                    let site = SiteKind::Compared { literal };
                    let items = matches!(op, CompareOpKind::In | CompareOpKind::NotIn) && *rhs == v;
                    let meets = Meets { kinds, items };
                    out.extend(self.site_meeting(v, at, span, site, kind, meets));
                }
            }
            InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                ..
            } if kind.tests_a_value() => {
                out.extend(self.site(v, at, span, SiteKind::Truth, kind));
            }
            InstKind::MethodCall {
                dst, recv, method, ..
            } if *recv == v => {
                // `.items()` pairs each key with the value it holds.
                if method == "items" {
                    out.push(Step::To(*dst, kind.item().in_tuple(1).holding()));
                } else if VALUE_METHODS.contains(&method.as_str()) {
                    out.push(Step::To(*dst, kind));
                }
            }
            InstKind::Call {
                dst,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let args = (args.as_slice(), *star_from);
                self.call_use(at, *dst, None, args, kwargs, v, kind, span, out);
            }
            InstKind::MethodCall {
                dst,
                recv,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let args = (args.as_slice(), *star_from);
                self.call_use(at, *dst, Some(*recv), args, kwargs, v, kind, span, out);
            }
            _ => {}
        }
    }

    /// What a call does with the data value `v` it is handed.
    #[allow(clippy::too_many_arguments)]
    fn call_use(
        &self,
        at: (BlockId, usize),
        dst: VarId,
        recv: Option<VarId>,
        (args, star_from): (&[VarId], Option<u8>),
        kwargs: &[(Option<String>, VarId)],
        v: VarId,
        kind: ValueKind,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        // A function keeping the kinds apart ends the flow.
        if self.called_rows(at).iter().any(|(_, e)| e.data_key) {
            return;
        }
        let first = args.first() == Some(&v);
        let passed = args.contains(&v) || kwargs.iter().any(|(_, a)| *a == v);
        match self.input.callees.get(&at) {
            Some(Callee::External(s)) => match s.as_str() {
                "builtins.bool" if first && kind.tests_a_value() => {
                    out.extend(self.site(v, at, span, SiteKind::Truth, kind));
                }
                // `dict(pairs)` hashes the first item of each pair (of a mapping, its keys).
                "builtins.dict" if first => {
                    let keys = kind.item().at(0);
                    out.extend(keys.and_then(|k| self.site(v, at, span, SiteKind::Hashed, k)));
                }
                s if first && (HASHING_BUILTINS.contains(&s) || HASHING_METHODS.contains(&s)) => {
                    out.extend(self.site(v, at, span, SiteKind::Hashed, kind));
                }
                // `enumerate(v)` pairs each item with its index, `zip(a, v)` with the items of
                // the other arguments: tuples holding the item at the argument's position.
                "builtins.enumerate" => {
                    if first {
                        out.push(Step::To(dst, kind.item().in_tuple(1).holding()));
                    }
                }
                "builtins.zip" => {
                    let star_from = star_from.map(usize::from);
                    for (position, _) in args.iter().enumerate().filter(|(_, a)| **a == v) {
                        let item = kind.item();
                        let held = match u8::try_from(position) {
                            Ok(at) if star_from.is_none_or(|s| position < s) => {
                                item.in_tuple(at).holding()
                            }
                            // `zip(*rows)` gives the columns of the rows: of tuples holding the
                            // value at one position, the column at that position holds it.
                            _ if star_from == Some(position)
                                && matches!(item.built, Built::Tuple(_)) =>
                            {
                                item
                            }
                            _ => item.holding(),
                        };
                        out.push(Step::To(dst, held));
                    }
                }
                s if HOLDING_BUILTINS.contains(&s) && args.contains(&v) => {
                    out.push(Step::To(dst, kind.item().holding()));
                }
                // `next(items)` gives back an item, `next(items, default)` may give `default`.
                "builtins.next" if first => out.push(Step::To(dst, kind.item())),
                "builtins.next" if args.get(1) == Some(&v) => out.push(Step::To(dst, kind)),
                s if (LIST_PUTS.iter()).any(|&(put, i)| put == s && args.get(i) == Some(&v)) => {
                    out.extend(recv.map(|r| Step::To(r, kind.holding())));
                }
                _ => {}
            },
            // What a call heki cannot resolve returns may hold the value it was handed.
            None | Some(Callee::Unresolved | Callee::TooMany(None)) if passed => {
                out.push(Step::To(
                    dst,
                    ValueKind {
                        opened: true,
                        ..kind.item()
                    },
                ));
            }
            _ => {}
        }
        let Some(call) = self.calls.get(&at) else {
            return;
        };
        if !passed {
            return;
        }
        let value = self.leaving(v, at.0, kind);
        for (callee, bound) in call.candidates {
            for (param, var) in bound {
                if *var == v {
                    out.push(Step::End(DataEnd::Arg {
                        site: call.span,
                        callee: callee.clone(),
                        param: *param,
                        value,
                    }));
                }
            }
        }
    }

    /// `Some(true)` when `v` is a constant (or a display of constants) that merges with a
    /// boolean (`True`, `False`, `0`, `1`, `0.0`, `1.0`), `None` when it is a constant that never
    /// does (`200`, `"a"`, `None`) or a value of the kinds `kinds` holding no boolean and no
    /// number (`str`, `bytes`, a module's `frozenset` of strings), `Some(false)` otherwise.
    fn may_merge(&self, v: VarId, kinds: JsonKinds) -> Option<bool> {
        if !kinds.boolean && !kinds.number {
            return None;
        }
        let Some(at) = self.defining(v) else {
            return Some(false);
        };
        let merges = |literal: &ConstLiteral| match literal {
            ConstLiteral::Bool(_) => Some(true),
            ConstLiteral::Int(n) => (*n == 0 || *n == 1).then_some(true),
            ConstLiteral::Float(text) => text
                .parse::<f64>()
                .is_ok_and(|x| x == 0.0 || x == 1.0)
                .then_some(true),
            _ => None,
        };
        match self.inst_kind(at) {
            InstKind::Const { literal, .. } => merges(literal),
            InstKind::AllocBuiltin { elems, .. } if !elems.is_empty() => {
                let consts: Option<Vec<&ConstLiteral>> = (elems.iter())
                    .map(|e| match self.defining(*e).map(|a| self.inst_kind(a)) {
                        Some(InstKind::Const { literal, .. }) => Some(literal),
                        _ => None,
                    })
                    .collect();
                match consts {
                    Some(consts) => consts.into_iter().find_map(merges),
                    None => Some(false),
                }
            }
            _ => Some(false),
        }
    }
}

// ----------------------------------------------------------------------------- propagation

/// Which sources a resolution takes as data values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    /// Every own source and the results of calls returning one (`DATA102`).
    Own,
    /// The values rows name that are not declared containers, and the results of calls returning
    /// one (`DATA103`).
    Loaded,
    /// What the caller passes for one parameter, as a value of this kind relative to what the
    /// caller's flow starts from ([`ValueKind::SOURCE`]: the caller's value itself).
    Param(u8, ValueKind),
}

impl Live {
    fn admits(self, source: &DataSource) -> bool {
        match self {
            Self::Own => source.is_own(),
            Self::Loaded => source.is_loaded(),
            Self::Param(i, _) => *source == DataSource::Param(i),
        }
    }
}

/// What a function's flows reach once the sources `live` admits hold data values, with the
/// results of project calls that return one (a callee returning a data value, or one of the
/// parameters a live flow is passed to).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resolved<'a> {
    /// How the values the function returns hold data values.
    pub returns: ValueKinds,
    /// The sites reached, each with the flow's source, the site as the flow records it, and the
    /// site with the kind of the value as it arrives there.
    pub sites: Vec<(&'a DataSource, &'a DataSite, DataSite)>,
    /// The project calls handing a live value to a parameter that reaches a site in the callee
    /// or further down.
    pub args: Vec<ArgReach<'a>>,
}

/// A project call handing a data value to a parameter that reaches a site.
#[derive(Debug, PartialEq, Eq)]
pub struct ArgReach<'a> {
    pub source: &'a DataSource,
    pub site: Span,
    pub callee: &'a FuncKey,
    /// The kind of the value handed over.
    pub passed: ValueKind,
    /// The kinds of the values the callee takes out of it that reach a hashing or equality site
    /// ([`DataValueFacts::hash_params`]), relative to what the flow starts from.
    pub hashed: ValueKinds,
    /// The same for truthiness sites, of the values that are data values, not sequences built
    /// of them ([`DataValueFacts::truth_params`]).
    pub truth: ValueKinds,
}

/// Resolve `facts` of a function against its callees' facts (`summary_of`), with the sources
/// `live` admits as data values. A flow starting from what a project call returns is resolved
/// once for each kind the callee may return, as a flow within one function is: a sequence the
/// callee built of data values is no data value, a position of a tuple holding the data value at
/// another is none, and a value out of a call heki cannot resolve is tested for truthiness
/// nowhere.
pub fn resolve<'a, 'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    facts: &'a DataValueFacts,
    live: Live,
) -> Resolved<'a> {
    static NONE: ValueKinds = ValueKinds(Vec::new());
    let callee = |k: &FuncKey| summary_of(k).and_then(|s| s.data_values.as_deref());
    // What a callee returns of its own does not depend on what the caller passes for a
    // parameter: a parameter's resolution starts from the parameter alone.
    let returns_one = |c: &'i DataValueFacts| match live {
        Live::Loaded => &c.returns_loaded,
        Live::Own => &c.returns,
        Live::Param(..) => &NONE,
    };
    let admitted = match live {
        Live::Param(_, kind) => kind,
        Live::Own | Live::Loaded => ValueKind::SOURCE,
    };
    let mut results: FxHashMap<Span, Vec<usize>> = FxHashMap::default();
    for (j, f) in facts.flows.iter().enumerate() {
        if let DataSource::Result { span, .. } = &f.source {
            results.entry(*span).or_default().push(j);
        }
    }
    // A node is a flow with the kind of the value it starts from. A flow is live when `live`
    // admits its source (a parameter's held as the caller passes it), or when its source is the
    // result of a call returning a data value: a callee that returns one of its own, or a live
    // flow handed to a parameter the callee returns. The second is reached from the live flows
    // over the calls.
    let returned_at = |(i, start): (usize, ValueKind), out: &mut Vec<(usize, ValueKind)>| {
        for end in &facts.flows[i].ends {
            if let DataEnd::Arg {
                site,
                callee: k,
                param,
                value,
            } = end
                && let Some(c) = callee(k)
                && let Some(passed) = start.then(*value)
            {
                for kind in (c.returns_param(*param).iter()).filter_map(|r| passed.then(r)) {
                    out.extend(results.get(site).into_iter().flatten().map(|j| (*j, kind)));
                }
            }
        }
    };
    let starts = (facts.flows.iter().enumerate()).flat_map(|(i, f)| {
        let admitted = live.admits(&f.source).then_some((i, admitted));
        let returned = (f.source.callees().iter())
            .filter_map(|k| callee(k).map(returns_one))
            .flat_map(ValueKinds::iter)
            .map(move |kind| (i, kind));
        admitted.into_iter().chain(returned)
    });
    let mut on: Vec<(usize, ValueKind)> = Vec::new();
    // Each flow is visited at most once for each kind: the walk ends within the budget of one
    // step per flow, kind and end.
    let budget = Budget::of_graph(
        "data value results",
        KINDS * facts.flows.iter().map(|f| 1 + f.ends.len()).sum::<usize>(),
    );
    // Past the budget the flows not yet visited stay off: fewer sites, never a wrong one.
    let _ = reach(&budget, starts, returned_at, |node| {
        on.push(node);
        Visit::<()>::Expand
    });
    let mut out = Resolved::default();
    for (i, start) in on {
        let flow = &facts.flows[i];
        for end in &flow.ends {
            match end {
                DataEnd::Return(kind) => {
                    if let Some(kind) = start.then(*kind) {
                        out.returns.insert(kind);
                    }
                }
                DataEnd::Site(site) => {
                    let Some(value) = start.then(site.value) else {
                        continue;
                    };
                    // A truthiness test tests a sequence built of data values, or a value out of
                    // a call heki cannot resolve, as no data value. Hashing and equality need a
                    // value that may still be a boolean or a number.
                    let reaches = match site.kind {
                        SiteKind::Truth => value.tests_a_value(),
                        SiteKind::Hashed | SiteKind::Compared { .. } => value.merges,
                    };
                    if reaches {
                        let reached = DataSite {
                            value,
                            ..site.clone()
                        };
                        out.sites.push((&flow.source, site, reached));
                    }
                }
                DataEnd::Arg {
                    site,
                    callee: k,
                    param,
                    value,
                } => {
                    let (Some(passed), Some(c)) = (start.then(*value), callee(k)) else {
                        continue;
                    };
                    // What the callee takes out of the value handed over, as the caller's flow
                    // reaches it.
                    let taken = |kinds: &ValueKinds, reaches: fn(ValueKind) -> bool| {
                        (kinds.iter())
                            .filter_map(|r| passed.then(r).filter(|k| reaches(*k)))
                            .collect::<ValueKinds>()
                    };
                    let hashed = taken(of_param(&c.hash_params, *param), |k| k.merges);
                    let truth = taken(of_param(&c.truth_params, *param), ValueKind::is_value);
                    if !hashed.is_empty() || !truth.is_empty() {
                        out.args.push(ArgReach {
                            source: &flow.source,
                            site: *site,
                            callee: k,
                            passed,
                            hashed,
                            truth,
                        });
                    }
                }
            }
        }
    }
    out.sites.sort();
    out.sites.dedup();
    out
}

/// The number of [`ValueKind`]s: what is taken (the source, a data value, an item, a position
/// of it or of an item) by what is built of it (nothing, a sequence, a tuple, a sequence of
/// tuples), opened or not, merging or not.
const KINDS: usize = (3 + 2 * POSITIONS as usize) * (2 + 2 * POSITIONS as usize) * 4;

/// Propagate the data value facts of one function: what it returns and which parameters reach
/// a site, from its own flows and its callees' propagated facts.
pub(crate) fn propagate<'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    s: &mut EffectSummary,
) {
    let Some(facts) = s.data_values.as_deref() else {
        return;
    };
    let own = resolve(summary_of, facts, Live::Own);
    let loaded = resolve(summary_of, facts, Live::Loaded);
    // The sites the function's own values reach are reported here, and a parameter reaching one
    // of them adds nothing for its callers. Both are compared as a flow starting from a data
    // value reaches them, whatever the callees return.
    let as_value = |site: &DataSite| DataSite {
        value: (ValueKind::VALUE.then(site.value)).unwrap_or(site.value),
        ..site.clone()
    };
    let reported: FxHashSet<DataSite> = (own.sites.iter())
        .filter(|(_, _, site)| site.kind != SiteKind::Truth)
        .chain(
            loaded
                .sites
                .iter()
                .filter(|(_, _, site)| site.kind == SiteKind::Truth),
        )
        .map(|(_, recorded, _)| as_value(recorded))
        .collect();
    let params = facts.flows.iter().filter_map(|f| match f.source {
        DataSource::Param(i) => Some(i),
        _ => None,
    });
    let (mut returns_params, mut hash_params, mut truth_params) =
        (Vec::new(), Vec::new(), Vec::new());
    for i in params {
        let r = resolve(summary_of, facts, Live::Param(i, ValueKind::SOURCE));
        // Only exact paths are handed up: a value out of a call heki cannot resolve stays a
        // local report.
        let fresh = (r.sites.iter())
            .filter(|(_, recorded, site)| {
                !site.value.opened && !reported.contains(&as_value(recorded))
            })
            .map(|(_, _, site)| site);
        let (mut hashed, mut tested) = (ValueKinds::default(), ValueKinds::default());
        for site in fresh {
            match site.kind {
                SiteKind::Truth => tested.insert(site.value),
                SiteKind::Hashed | SiteKind::Compared { .. } => hashed.insert(site.value),
            }
        }
        for a in r.args.iter().filter(|a| !a.passed.opened) {
            a.hashed.iter().for_each(|k| hashed.insert(k));
            a.truth.iter().for_each(|k| tested.insert(k));
        }
        for (kinds, of_params) in [
            (r.returns, &mut returns_params),
            (hashed, &mut hash_params),
            (tested, &mut truth_params),
        ] {
            if !kinds.is_empty() {
                of_params.push((i, kinds));
            }
        }
    }
    let (returns, returns_loaded) = (own.returns, loaded.returns);
    let facts = s.data_values.as_deref_mut().expect("checked above");
    facts.returns = returns;
    facts.returns_loaded = returns_loaded;
    facts.returns_params = returns_params;
    facts.hash_params = hash_params;
    facts.truth_params = truth_params;
}
