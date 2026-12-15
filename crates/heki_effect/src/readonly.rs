//! `MUT202` return flow: which part of a value is
//! shared with the other callers of a read-only producer, how a value derived from it keeps that
//! sharing, and which call results a function may return.
//!
//! The derivations below are the in-function transfer of `MUT202` (`heki_rules` applies them
//! forward, from the producer's call). The extractor applies them backward, from the values a
//! function returns: a function that returns a producer's value, or a part of it, becomes a
//! producer itself. Its summary carries a [`ProtectedReturn`], propagated bottom-up over the call
//! graph, so a wrapper needs no configuration of its own.

use crate::{Callee, MayGiven, ModuleDecls, SharedChain};
use heki_ir::walk::{Budget, FnShape, Visit, reach};
use heki_ir::{ConstLiteral, DictEntry, Inst, InstKind, IrFunction, PhiNode, Terminator, VarId};
use heki_kb::{CopyDepth, EffectiveEcosystemKb};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Builtin sequences whose slices are new objects holding the same elements (`xs[:]`,
/// `xs[1:]`): a slice of one is a shallow copy. Other objects' slices may be views (`numpy`).
pub const SLICE_COPYING_TYPES: &[&str] = &[
    "builtins.list",
    "builtins.bytearray",
    "builtins.tuple",
    "builtins.str",
    "builtins.bytes",
];

/// The step from `obj` to what the `SubscriptLoad` `inst` reads from it: an item of target
/// unpacking, a shallow copy for a slice of a builtin sequence (`obj_type`, its inferred class),
/// or an element.
pub fn subscript_step(shape: &FnShape<'_>, inst: &Inst, obj_type: Option<&str>) -> ReturnStep {
    match &inst.kind {
        InstKind::SubscriptLoad { index, .. }
            if crate::consumption::is_unpacking(shape, *index, inst.span) =>
        {
            ReturnStep::TARGET_ITEM
        }
        // A slice copies unless the value's class is known to share its storage (a NumPy
        // view): an unannotated value is far more often a list, and a report needs evidence.
        InstKind::SubscriptLoad { is_slice: true, .. }
            if obj_type.is_none_or(|t| SLICE_COPYING_TYPES.contains(&t)) =>
        {
            ReturnStep::SHALLOW_COPY
        }
        _ => ReturnStep::ELEMENT,
    }
}

/// Whether a read at a constant position (`step`, as [`subscript_step`] gives it) of a value that
/// may be a fixed-length tuple there also reads what the value is where it is no such tuple (another
/// exit's value, another input of a phi): a constant subscript does, an index into a dict or a list
/// reaching its items; target unpacking does not, its targets naming the tuple's positions (a
/// mapping unpacks to its keys).
pub fn position_reads_other_values(step: ReturnStep) -> bool {
    step != ReturnStep::TARGET_ITEM
}

/// The values a display that only unpacks others copies into the container it makes: the
/// one `**m` entry of a dict display, or the starred elements of a list, tuple, or set display
/// (`{**m}`, `[*xs, *ys]`). The new container is a shallow copy of each
/// ([`ReturnStep::SHALLOW_COPY`]). A dict display with more entries (`{**m, "k": []}`,
/// `{**m, **fresh}`) is not followed: which of its items are the copied ones depends on keys
/// the shared value does not carry.
pub fn display_copies<'i>(f: &IrFunction, kind: &'i InstKind) -> &'i [VarId] {
    match kind {
        InstKind::DictLiteral { entries, .. } => match entries.as_slice() {
            [DictEntry::Unpack { dict }] => std::slice::from_ref(dict),
            _ => &[],
        },
        InstKind::AllocBuiltin { elems, .. } if elems.iter().all(|v| f.is_unpacked(*v)) => elems,
        _ => &[],
    }
}

/// A copy an instruction makes of the values it is given alone ([`copy_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyOf<'i> {
    /// The copied values: the receiver, the one argument, or the unpacked values of a display.
    pub operands: &'i [VarId],
    /// It copies what they hold too.
    pub deep: bool,
}

/// The copy the instruction `kind` (a call resolved as `callee`) makes of the values it is
/// given alone, by the one table of copies: a display that only unpacks them
/// ([`display_copies`]: `{**m}`, `[*xs]`), or a call copying its receiver or its one argument
/// ([`call_derivation`]: `x.copy()`, `dict(x)`, `copy.copy(x)`, `copy.deepcopy(x)`). A copy
/// given other arguments (`dict(m, k=v)`, `replace(x, f=v)`, `model_copy(update=...)`) holds
/// values of its own besides the copied ones, so it is no copy here.
pub fn copy_of<'i>(
    f: &IrFunction,
    kind: &'i InstKind,
    callee: &Callee,
    kb: &EffectiveEcosystemKb,
) -> Option<CopyOf<'i>> {
    let (operands, method) = match kind {
        InstKind::DictLiteral { .. } | InstKind::AllocBuiltin { .. } => {
            let operands = display_copies(f, kind);
            return (!operands.is_empty()).then_some(CopyOf {
                operands,
                deep: false,
            });
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            ..
        } if args.is_empty() && kwargs.is_empty() => {
            (std::slice::from_ref(recv), Some(method.as_str()))
        }
        // A function of a module (`copy.copy(x)`) is a method call on the module.
        InstKind::Call {
            args,
            kwargs,
            star_from: None,
            ..
        }
        | InstKind::MethodCall {
            args,
            kwargs,
            star_from: None,
            ..
        } if args.len() == 1 && kwargs.is_empty() => (args.as_slice(), None),
        InstKind::Call {
            args,
            kwargs,
            star_from: None,
            ..
        } => (
            std::slice::from_ref(unpacked_mapping(callee, args, kwargs)?),
            None,
        ),
        _ => return None,
    };
    match call_derivation(method, callee, kb, false, false)? {
        Derivation::DeepCopy => Some(CopyOf {
            operands,
            deep: true,
        }),
        Derivation::Step(ReturnStep::SHALLOW_COPY) => Some(CopyOf {
            operands,
            deep: false,
        }),
        Derivation::Step(_) => None,
    }
}

/// The mapping `dict(**m)` copies: the one `**` argument of a call of the builtin `dict` given
/// nothing else (a `dict` the module binds itself is no builtin).
fn unpacked_mapping<'i>(
    callee: &Callee,
    args: &[VarId],
    kwargs: &'i [(Option<String>, VarId)],
) -> Option<&'i VarId> {
    match (callee, args, kwargs) {
        (Callee::External(symbol), [], [(None, mapping)]) if symbol == "builtins.dict" => {
            Some(mapping)
        }
        _ => None,
    }
}

/// The operand a call's result derives from when it copies or views its first argument
/// ([`call_derivation`] with no method), with whether the call is given other arguments too
/// (`own_items`): the first positional argument, or the mapping `dict(**m)` copies.
pub fn first_operand(
    callee: &Callee,
    args: &[VarId],
    kwargs: &[(Option<String>, VarId)],
) -> Option<(VarId, bool)> {
    if let Some(mapping) = unpacked_mapping(callee, args, kwargs) {
        return Some((*mapping, false));
    }
    let first = *args.first()?;
    Some((first, args.len() > 1 || !kwargs.is_empty()))
}

/// Methods returning (views of) a container's elements.
pub const ELEMENT_ACCESSORS: &[&str] = &["get", "__getitem__", "values", "items"];
/// Methods returning a copy of their receiver.
pub const COPY_METHODS: &[&str] = &["copy", "model_copy", "__copy__", "__deepcopy__"];

/// Which parts of a value the other callers of a read-only producer share.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Shared {
    /// The object itself: changing its attributes or items is a violation.
    pub object: bool,
    /// The values below it (attributes, items, elements), at any depth.
    pub elements: bool,
}

impl Shared {
    /// The result of a producer: the object, and with `deep` the values below it.
    pub fn produced(deep: bool) -> Self {
        Self {
            object: true,
            elements: deep,
        }
    }

    /// Whether any part is shared.
    pub fn any(self) -> bool {
        self.object || self.elements
    }

    /// A value that may be either: what either shares.
    pub fn join(self, other: Self) -> Self {
        Self {
            object: self.object || other.object,
            elements: self.elements || other.elements,
        }
    }
}

/// What a value shares under each `readonly-returns` contract that protects it, by the
/// contract's place in the configuration's array, sorted; a contract under which nothing of the
/// value is shared is left out. A producer's result is the object itself under every contract
/// naming the producer, and the values below it under the deep ones; a step or a join applies
/// to each contract's sharing as to [`Shared`], so a report can name the contracts its change
/// breaks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContractSharing(Vec<(u32, Shared)>);

impl ContractSharing {
    /// The result of a producer that the contracts `naming` name, each given by its place and
    /// its `deep`.
    pub fn produced(naming: impl IntoIterator<Item = (u32, bool)>) -> Self {
        let mut out = Self::default();
        for (place, deep) in naming {
            out.add(place, Shared::produced(deep));
        }
        out
    }

    fn add(&mut self, place: u32, shared: Shared) {
        match self.0.binary_search_by_key(&place, |(p, _)| *p) {
            Ok(i) => self.0[i].1 = self.0[i].1.join(shared),
            Err(i) => self.0.insert(i, (place, shared)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the value shares under any of the contracts.
    pub fn shared(&self) -> Shared {
        (self.0.iter()).fold(Shared::default(), |all, (_, s)| all.join(*s))
    }

    /// The sharing of the value derived by `step`.
    #[must_use]
    pub fn apply(&self, step: ReturnStep) -> Self {
        let derived = self.0.iter().map(|&(p, s)| (p, step.apply(s)));
        Self(derived.filter(|(_, s)| s.any()).collect())
    }

    /// A value that may be either: what either shares under each contract.
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        let mut out = self.clone();
        for &(place, shared) in &other.0 {
            out.add(place, shared);
        }
        out
    }

    /// The places of the contracts under whose sharing `breaks` holds.
    pub fn places(&self, breaks: impl Fn(Shared) -> bool) -> Vec<u32> {
        (self.0.iter())
            .filter(|(_, s)| breaks(*s))
            .map(|(p, _)| *p)
            .collect()
    }
}

/// How a value derived from another keeps that value's sharing: the derived object is shared
/// when the source object is (`from_object`) or when the values below the source are
/// (`from_elements`); the values below stay shared as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ReturnStep {
    pub from_object: bool,
    pub from_elements: bool,
}

impl ReturnStep {
    /// The value itself: a copy of the reference, an iterator over it.
    pub const ITSELF: Self = Self {
        from_object: true,
        from_elements: false,
    };
    /// A value below it: an attribute, an item, an element of an iteration.
    pub const ELEMENT: Self = Self {
        from_object: false,
        from_elements: true,
    };
    /// An item of target unpacking (`a, b = value`, `consumption::is_unpacking`): shared like
    /// the value when the value is, else like an element.
    pub const TARGET_ITEM: Self = Self {
        from_object: true,
        from_elements: true,
    };
    /// A shallow copy: a new object that still holds the shared values below it.
    pub const SHALLOW_COPY: Self = Self {
        from_object: false,
        from_elements: false,
    };

    /// The sharing of the derived value.
    pub fn apply(self, source: Shared) -> Shared {
        Shared {
            object: (self.from_object && source.object) || (self.from_elements && source.elements),
            elements: source.elements,
        }
    }

    /// `self` applied to the result of `first`.
    pub fn after(self, first: Self) -> Self {
        Self {
            from_object: self.from_object && first.from_object,
            from_elements: (self.from_object && first.from_elements) || self.from_elements,
        }
    }

    /// A value derived by either step (paths joining at a phi).
    pub fn join(self, other: Self) -> Self {
        Self {
            from_object: self.from_object || other.from_object,
            from_elements: self.from_elements || other.from_elements,
        }
    }
}

/// How a call's result derives from the operand it reads for `MUT202`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Derivation {
    /// A deep copy: nothing of the operand is shared.
    DeepCopy,
    /// A shallow copy ([`ReturnStep::SHALLOW_COPY`]) or an element view
    /// ([`ReturnStep::ELEMENT`]).
    Step(ReturnStep),
}

/// The derivation of a call's result from its receiver (`method` set: copy methods, element
/// accessors) or from its first argument (`method` `None`), for the resolved `callee`: copy
/// sanitizers of the catalog copy as deeply as their entry says, and copy methods of a receiver
/// that is no project class copy, deeply for `__deepcopy__` and `model_copy(deep=True)`
/// (`deep_kwarg`). A copy method a project class defines copies as deeply as its own body does,
/// which its summary says (`EffectSummary::returns_protected`), not its name. A `dict` built
/// from a mapping and other arguments (`own_items`: `dict(m, k=v)`) holds their values under
/// their keys, so it is not followed, as a dict display with entries of its own is not
/// ([`display_copies`]). A call the catalog says returns what it reads of its first argument
/// (`returns_read`: `itemgetter(k)(obj)` is `obj[k]`) gives an element of it.
pub fn call_derivation(
    method: Option<&str>,
    callee: &Callee,
    kb: &EffectiveEcosystemKb,
    deep_kwarg: bool,
    own_items: bool,
) -> Option<Derivation> {
    let symbol = match callee {
        Callee::External(s) => s.as_str(),
        _ => "",
    };
    if method.is_none() && own_items && matches!(symbol, "builtins.dict" | "builtins.frozendict") {
        return None;
    }
    let reads_operand = method.is_none()
        && (kb.invoked(symbol).into_iter())
            .flat_map(|i| &i.values)
            .any(|v| v.returns_read && v.names(Some(0), None));
    if reads_operand {
        return Some(Derivation::Step(ReturnStep::ELEMENT));
    }
    let catalogued = kb.lookup(symbol).and_then(|e| e.copy_sanitizer);
    let copies_by_name =
        method.is_some_and(|m| COPY_METHODS.contains(&m)) && !matches!(callee, Callee::Project(..));
    if catalogued.is_some() || copies_by_name {
        let deep_copy = catalogued == Some(CopyDepth::Deep)
            || method == Some("__deepcopy__")
            || method == Some("model_copy") && deep_kwarg;
        return Some(if deep_copy {
            Derivation::DeepCopy
        } else {
            Derivation::Step(ReturnStep::SHALLOW_COPY)
        });
    }
    method
        .filter(|m| ELEMENT_ACCESSORS.contains(m))
        .map(|_| Derivation::Step(ReturnStep::ELEMENT))
}

/// Whether a copy call asks for a deep copy (`model_copy(deep=True)`, `is_true` deciding a
/// keyword's value). Pydantic assigns the values of `update` to the copy by reference after
/// copying, so a copy with `update` (or with a `**` mapping that may hold it) is a shallow one.
pub fn deep_copy_requested(
    kwargs: &[(Option<String>, VarId)],
    is_true: impl Fn(VarId) -> bool,
) -> bool {
    let deep = kwargs
        .iter()
        .any(|(k, v)| k.as_deref() == Some("deep") && is_true(*v));
    deep && kwargs
        .iter()
        .all(|(k, _)| k.as_deref().is_some_and(|k| k != "update"))
}

/// A builtin container whose methods change it in place: the one a cached function hands out on
/// every live return (`MUT114`, which knows `list`, `dict`, and `set`), or the new object a
/// change is applied to (`MUT119`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerKind {
    List,
    Dict,
    Set,
    Bytearray,
    Deque,
}

impl ContainerKind {
    /// The builtin class.
    pub fn class(self) -> &'static str {
        match self {
            Self::List => "builtins.list",
            Self::Dict => "builtins.dict",
            Self::Set => "builtins.set",
            Self::Bytearray => "builtins.bytearray",
            Self::Deque => "collections.deque",
        }
    }

    /// The kind whose class is `class`, among every kind.
    pub fn of_class(class: &str) -> Option<Self> {
        Self::EVERY.into_iter().find(|k| k.class() == class)
    }

    /// One bit per kind, for sets of kinds.
    pub fn bit(self) -> u8 {
        1 << self as u8
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Dict => "dict",
            Self::Set => "set",
            Self::Bytearray => "bytearray",
            Self::Deque => "deque",
        }
    }

    /// The kinds a receiver of unknown kind is read as ([`container_mutator`]) and a cached
    /// result can be.
    pub const ALL: [Self; 3] = [Self::List, Self::Dict, Self::Set];

    pub const EVERY: [Self; 5] = [
        Self::List,
        Self::Dict,
        Self::Set,
        Self::Bytearray,
        Self::Deque,
    ];

    /// The methods that change a container of this kind in place: the one table of the builtin
    /// containers' changing methods ([`container_mutator`] reads it too).
    pub fn mutators(self) -> &'static [&'static str] {
        match self {
            Self::List => &[
                "append", "extend", "insert", "pop", "remove", "clear", "sort", "reverse",
            ],
            Self::Dict => &["update", "pop", "popitem", "clear", "setdefault"],
            Self::Set => &[
                "add",
                "discard",
                "remove",
                "pop",
                "clear",
                "update",
                "difference_update",
                "intersection_update",
                "symmetric_difference_update",
            ],
            Self::Bytearray => &[
                "append", "extend", "insert", "pop", "remove", "clear", "reverse",
            ],
            Self::Deque => &[
                "append",
                "appendleft",
                "extend",
                "extendleft",
                "insert",
                "pop",
                "popleft",
                "remove",
                "clear",
                "reverse",
                "rotate",
            ],
        }
    }

    /// The methods of the read-only type of a container of this kind (`Sequence` for the
    /// sequences, `Mapping`, `AbstractSet`): a value annotated with that type has only these.
    pub fn read_only_methods(self) -> &'static [&'static str] {
        match self {
            Self::List | Self::Bytearray | Self::Deque => &[
                "index",
                "count",
                "__getitem__",
                "__len__",
                "__contains__",
                "__iter__",
                "__reversed__",
            ],
            Self::Dict => &[
                "get",
                "keys",
                "items",
                "values",
                "__getitem__",
                "__len__",
                "__contains__",
                "__iter__",
                "__eq__",
                "__ne__",
            ],
            Self::Set => &[
                "isdisjoint",
                "__contains__",
                "__len__",
                "__iter__",
                "__le__",
                "__lt__",
                "__ge__",
                "__gt__",
                "__eq__",
                "__ne__",
                "__and__",
                "__or__",
                "__sub__",
                "__xor__",
            ],
        }
    }

    /// Whether the changing method `method` returns a value the call is for (`pop`), not
    /// `None`.
    pub fn returns_value(method: &str) -> bool {
        matches!(method, "pop" | "popitem" | "popleft" | "setdefault")
    }

    /// Whether `method` changes a container of this kind in place.
    pub fn mutator(self, method: &str) -> bool {
        self.mutators().contains(&method)
    }

    /// Whether an item store or delete (`x[k] = v`, `del x[k]`) changes a container of this kind.
    pub fn takes_item_stores(self) -> bool {
        !matches!(self, Self::Set)
    }

    /// Whether the augmented assignment `x <op>= y` changes a container of this kind in place.
    pub fn in_place_op(self, op: heki_ir::BinOpKind) -> bool {
        use heki_ir::BinOpKind::{Add, BitAnd, BitOr, BitXor, Mult, Sub};
        match self {
            Self::List | Self::Bytearray | Self::Deque => matches!(op, Add | Mult),
            Self::Dict => matches!(op, BitOr),
            Self::Set => matches!(op, BitOr | BitAnd | Sub | BitXor),
        }
    }
}

/// Whether `method` changes a builtin list, dict, or set in place when the receiver's kind is
/// not known: a changing method of some kind ([`ContainerKind::mutators`]), or the item store or
/// delete an assignment calls (`__setitem__`, `__delitem__`).
pub fn container_mutator(method: &str) -> bool {
    ContainerKind::ALL.iter().any(|k| k.mutator(method))
        || matches!(method, "__setitem__" | "__delitem__")
}

/// The receiver the instruction `kind` may change in place as a builtin list, dict, or set of
/// unknown kind: a call of a changing method of some kind ([`container_mutator`]) with arguments
/// it takes. These methods take their arguments by position, at most [`most_positional`] of
/// them, and no keyword but those of `list.sort` and the items `dict.update` stores. Any other
/// call raises `TypeError` before it changes anything: `resolver.reverse(name)` calls no
/// `list.reverse()`.
pub fn container_call_receiver(kind: &InstKind) -> Option<VarId> {
    let InstKind::MethodCall {
        recv,
        method,
        args,
        kwargs,
        star_from,
        ..
    } = kind
    else {
        return None;
    };
    // `*rest` may unpack nothing: only the arguments before it are certain.
    let positional = star_from.map_or(args.len(), usize::from);
    let takes_keyword = |name: &str| match method.as_str() {
        "sort" => matches!(name, "key" | "reverse"),
        "update" => true,
        _ => false,
    };
    let takes_arguments = positional <= most_positional(method)
        && (kwargs.iter())
            .filter_map(|(name, _)| name.as_deref())
            .all(takes_keyword);
    (container_mutator(method) && takes_arguments).then_some(*recv)
}

/// The most positional arguments the changing method `method` takes, of the builtin list, dict,
/// and set that have it (`dict.pop(key, default)`, `set.update(*others)`).
fn most_positional(method: &str) -> usize {
    match method {
        "clear" | "popitem" | "reverse" | "sort" => 0,
        "insert" | "pop" | "setdefault" | "__setitem__" => 2,
        "update" | "difference_update" | "intersection_update" => usize::MAX,
        _ => 1,
    }
}

/// The methods of the builtin containers, besides the changing ones, whose result holds none of
/// their receiver: a count, a test, an item, text, `None`, or a new object. What `keys`,
/// `values`, `items`, `__iter__`, and `__reversed__` return holds the container (a view or an
/// iterator), and so does an in-place operator's result (`__iadd__` returns it).
const DETACHED_RESULT_METHODS: &[&str] = &[
    "__contains__",
    "__copy__",
    "__delitem__",
    "__getitem__",
    "__len__",
    "__setitem__",
    "copy",
    "count",
    "decode",
    "difference",
    "endswith",
    "find",
    "fromkeys",
    "get",
    "hex",
    "index",
    "intersection",
    "isdisjoint",
    "issubset",
    "issuperset",
    "rfind",
    "rindex",
    "startswith",
    "symmetric_difference",
    "union",
];

/// Whether what `method` returns holds none of its receiver, on every builtin container kind that
/// has the method: a changing method ([`ContainerKind::mutators`], which returns `None` or an
/// item) or one of [`DETACHED_RESULT_METHODS`].
pub fn result_detached_from_container(method: &str) -> bool {
    ContainerKind::EVERY.iter().any(|k| k.mutator(method))
        || DETACHED_RESULT_METHODS.contains(&method)
}

/// Whether what `method` returns, on every builtin container kind that has the method, is a view
/// of its receiver or an iterator over it, which holds nothing else.
pub fn returns_container_view(method: &str) -> bool {
    matches!(
        method,
        "__iter__" | "__reversed__" | "items" | "keys" | "values"
    )
}

/// What a class of a container family is to the family's builtin ([`ContainerFamily`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FamilyRole {
    /// The builtin itself, or its `typing` alias (`list`, `typing.List`).
    Builtin,
    /// A standard-library class deriving from the builtin that annotations name as a container
    /// of the family (`collections.OrderedDict` is a `dict`): under R2 a value of the builtin may
    /// be one, or an instance of a project class deriving from one.
    Derived,
    /// Another standard-library class deriving from the builtin (`traceback.StackSummary` is a
    /// `list`), or the builtin under another name: a value of the builtin may be an instance of
    /// a project class deriving from it, and annotations do not read it.
    Lineage,
    /// The read-only ABC of the family (`Sequence`, `Mapping`, `collections.abc.Set`, and the
    /// `typing` spellings).
    ReadOnly,
    /// The mutable ABC of the family (`MutableSequence`, `MutableMapping`, `MutableSet`).
    Mutable,
    /// A narrower ABC of the family (`KeysView` is a `Set`).
    Abc,
    /// Another standard-library class that CPython registers with an ABC of the family or that
    /// derives from one, whose methods the read-only ABC lists are the interpreter's own
    /// (`tuple`, `deque`, a named tuple); `mutable`: it is an instance of the mutable ABC.
    Native { mutable: bool },
    /// The same, with some of those methods Python code (`UserDict`, `ChainMap`, `StrEnum`).
    Implements { mutable: bool },
}

/// How much of a family a value annotated with one of its classes may be: the builtin and its
/// lineage, the mutable ABC's classes, or the read-only ABC's (every class of the family).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FamilyLevel {
    Builtin,
    Mutable,
    ReadOnly,
}

impl FamilyLevel {
    pub const EVERY: [Self; 3] = [Self::Builtin, Self::Mutable, Self::ReadOnly];

    /// The role of the classes a value annotated with is read at this level.
    pub fn role(self) -> FamilyRole {
        match self {
            Self::Builtin => FamilyRole::Builtin,
            Self::Mutable => FamilyRole::Mutable,
            Self::ReadOnly => FamilyRole::ReadOnly,
        }
    }

    /// Whether an instance of a class of `role` is a value at this level.
    pub fn admits(self, role: FamilyRole) -> bool {
        use FamilyRole::{Abc, Builtin, Derived, Implements, Lineage, Mutable, Native, ReadOnly};
        match role {
            Builtin | Derived | Lineage => true,
            Mutable | Native { mutable: true } | Implements { mutable: true } => {
                self != Self::Builtin
            }
            ReadOnly | Abc | Native { mutable: false } | Implements { mutable: false } => {
                self == Self::ReadOnly
            }
        }
    }
}

/// One class of the container families of `list`, `dict`, and `set`, by the fqn an annotation
/// or a base resolves to: the one table the readers of these classes share. It lists the
/// standard library's public classes of the families that a class can derive from, as
/// `tests/sentinel/verify_container_families.py` checks against CPython, and the read-only
/// classes of the families that no class can derive from (`range`, `types.MappingProxyType`).
#[derive(Debug, Clone, Copy)]
pub struct ContainerFamily {
    pub class: &'static str,
    pub kind: ContainerKind,
    pub role: FamilyRole,
}

/// A row of [`ContainerFamily::TABLE`].
macro_rules! row {
    ($class:literal, $kind:expr, $role:expr $(,)?) => {
        ContainerFamily {
            class: $class,
            kind: $kind,
            role: $role,
        }
    };
}

impl ContainerFamily {
    pub const TABLE: &[Self] = {
        use ContainerKind::{Dict, List, Set};
        use FamilyRole::{Abc, Builtin, Derived, Implements, Lineage, Mutable, Native, ReadOnly};
        &[
            row!("builtins.list", List, Builtin),
            row!("typing.List", List, Builtin),
            row!("typing.Sequence", List, ReadOnly),
            row!("collections.abc.Sequence", List, ReadOnly),
            row!("typing.MutableSequence", List, Mutable),
            row!("collections.abc.MutableSequence", List, Mutable),
            row!("collections.abc.ByteString", List, Abc),
            row!("typing.ByteString", List, Abc),
            row!("importlib.metadata.DeprecatedList", List, Lineage),
            row!("importlib.metadata.EntryPoints", List, Lineage),
            row!("logging.config.ConvertingList", List, Lineage),
            row!("traceback.StackSummary", List, Lineage),
            row!("xml.dom.minicompat.NodeList", List, Lineage),
            row!("array.ArrayType", List, Native { mutable: true }),
            row!("array.array", List, Native { mutable: true }),
            row!("builtins.bytearray", List, Native { mutable: true }),
            row!("collections.deque", List, Native { mutable: true }),
            row!("typing.Deque", List, Native { mutable: true }),
            row!("collections.UserList", List, Implements { mutable: true }),
            row!(
                "multiprocessing.managers.BaseListProxy",
                List,
                Implements { mutable: true },
            ),
            row!(
                "multiprocessing.managers.ListProxy",
                List,
                Implements { mutable: true },
            ),
            row!("builtins.bytes", List, Native { mutable: false }),
            row!("builtins.range", List, Native { mutable: false }),
            row!("builtins.str", List, Native { mutable: false }),
            row!("builtins.tuple", List, Native { mutable: false }),
            row!("typing.NamedTuple", List, Native { mutable: false }),
            row!("typing.Text", List, Native { mutable: false }),
            row!("typing.Tuple", List, Native { mutable: false }),
            row!("codecs.CodecInfo", List, Native { mutable: false }),
            row!("decimal.DecimalTuple", List, Native { mutable: false }),
            row!("difflib.Match", List, Native { mutable: false }),
            row!("dis.Instruction", List, Native { mutable: false }),
            row!("dis.Positions", List, Native { mutable: false }),
            row!("doctest.TestResults", List, Native { mutable: false }),
            row!(
                "email.headerregistry.BaseHeader",
                List,
                Native { mutable: false },
            ),
            row!(
                "importlib.resources.Resource",
                List,
                Native { mutable: false },
            ),
            row!("inspect.ArgInfo", List, Native { mutable: false }),
            row!("inspect.Arguments", List, Native { mutable: false }),
            row!("inspect.Attribute", List, Native { mutable: false }),
            row!("inspect.ClosureVars", List, Native { mutable: false }),
            row!("inspect.FrameInfo", List, Native { mutable: false }),
            row!("inspect.FullArgSpec", List, Native { mutable: false }),
            row!("inspect.Traceback", List, Native { mutable: false }),
            row!(
                "multiprocessing.process.AuthenticationString",
                List,
                Native { mutable: false },
            ),
            row!("nntplib.ArticleInfo", List, Native { mutable: false }),
            row!("nntplib.GroupInfo", List, Native { mutable: false }),
            row!("pkgutil.ModuleInfo", List, Native { mutable: false }),
            row!("platform.AndroidVer", List, Native { mutable: false }),
            row!("platform.IOSVersionInfo", List, Native { mutable: false }),
            row!("sched.Event", List, Native { mutable: false }),
            row!("selectors.SelectorKey", List, Native { mutable: false }),
            row!("sndhdr.SndHeaders", List, Native { mutable: false }),
            row!("sqlite3.Row", List, Native { mutable: false }),
            row!("ssl.DefaultVerifyPaths", List, Native { mutable: false }),
            row!(
                "statistics.LinearRegression",
                List,
                Native { mutable: false },
            ),
            row!("tokenize.TokenInfo", List, Native { mutable: false }),
            row!("turtle.Vec2D", List, Native { mutable: false }),
            row!("urllib.parse.DefragResult", List, Native { mutable: false }),
            row!(
                "urllib.parse.DefragResultBytes",
                List,
                Native { mutable: false },
            ),
            row!("urllib.parse.ParseResult", List, Native { mutable: false }),
            row!(
                "urllib.parse.ParseResultBytes",
                List,
                Native { mutable: false },
            ),
            row!("urllib.parse.SplitResult", List, Native { mutable: false }),
            row!(
                "urllib.parse.SplitResultBytes",
                List,
                Native { mutable: false },
            ),
            row!(
                "urllib.robotparser.RequestRate",
                List,
                Native { mutable: false },
            ),
            row!(
                "xml.dom.minicompat.EmptyNodeList",
                List,
                Native { mutable: false },
            ),
            row!(
                "collections.UserString",
                List,
                Implements { mutable: false },
            ),
            row!("enum.EnumCheck", List, Implements { mutable: false }),
            row!("enum.FlagBoundary", List, Implements { mutable: false }),
            row!("enum.StrEnum", List, Implements { mutable: false }),
            row!("http.HTTPMethod", List, Implements { mutable: false }),
            row!(
                "logging.config.ConvertingTuple",
                List,
                Implements { mutable: false },
            ),
            row!("platform.uname_result", List, Implements { mutable: false }),
            row!("pstats.SortKey", List, Implements { mutable: false }),
            row!("ssl.Purpose", List, Implements { mutable: false }),
            row!(
                "symtable.SymbolTableType",
                List,
                Implements { mutable: false },
            ),
            row!("tkinter.EventType", List, Implements { mutable: false }),
            row!("tracemalloc.Traceback", List, Implements { mutable: false }),
            row!("builtins.dict", Dict, Builtin),
            row!("typing.Dict", Dict, Builtin),
            row!("typing.Mapping", Dict, ReadOnly),
            row!("collections.abc.Mapping", Dict, ReadOnly),
            row!("typing.MutableMapping", Dict, Mutable),
            row!("collections.abc.MutableMapping", Dict, Mutable),
            row!("collections.OrderedDict", Dict, Derived),
            row!("collections.defaultdict", Dict, Derived),
            row!("collections.Counter", Dict, Derived),
            row!("typing.OrderedDict", Dict, Derived),
            row!("typing.DefaultDict", Dict, Derived),
            row!("typing.Counter", Dict, Derived),
            row!("distutils.command.bdist.ListCompat", Dict, Lineage),
            row!("enum.EnumDict", Dict, Lineage),
            row!("http.cookies.BaseCookie", Dict, Lineage),
            row!("http.cookies.Morsel", Dict, Lineage),
            row!("http.cookies.SimpleCookie", Dict, Lineage),
            row!("importlib.metadata.SelectableGroups", Dict, Lineage),
            row!("logging.config.ConvertingDict", Dict, Lineage),
            row!("builtins.frozendict", Dict, Native { mutable: false }),
            row!("types.MappingProxyType", Dict, Native { mutable: false }),
            row!("collections.ChainMap", Dict, Implements { mutable: true }),
            row!("typing.ChainMap", Dict, Implements { mutable: true }),
            row!("collections.UserDict", Dict, Implements { mutable: true }),
            row!(
                "configparser.ConfigParser",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "configparser.ConverterMapping",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "configparser.RawConfigParser",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "configparser.SafeConfigParser",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "configparser.SectionProxy",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "multiprocessing.managers.DictProxy",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "multiprocessing.managers.SetProxy",
                Dict,
                Implements { mutable: true },
            ),
            row!("shelve.BsdDbShelf", Dict, Implements { mutable: true }),
            row!("shelve.DbfilenameShelf", Dict, Implements { mutable: true }),
            row!("shelve.Shelf", Dict, Implements { mutable: true }),
            row!(
                "weakref.WeakKeyDictionary",
                Dict,
                Implements { mutable: true },
            ),
            row!(
                "weakref.WeakValueDictionary",
                Dict,
                Implements { mutable: true },
            ),
            row!("builtins.set", Set, Builtin),
            row!("typing.Set", Set, Builtin),
            row!("typing.AbstractSet", Set, ReadOnly),
            row!("collections.abc.Set", Set, ReadOnly),
            row!("typing.MutableSet", Set, Mutable),
            row!("collections.abc.MutableSet", Set, Mutable),
            row!("collections.abc.ItemsView", Set, Abc),
            row!("collections.abc.KeysView", Set, Abc),
            row!("typing.ItemsView", Set, Abc),
            row!("typing.KeysView", Set, Abc),
            row!("distutils.dir_util.SkipRepeatAbsolutePaths", Set, Lineage),
            row!("multiprocessing.managers.ProcessLocalSet", Set, Lineage),
            row!("builtins.frozenset", Set, Native { mutable: false }),
            row!("typing.FrozenSet", Set, Native { mutable: false }),
            row!("weakref.WeakSet", Set, Implements { mutable: true }),
        ]
    };

    /// The row of the resolved class `class`.
    pub fn of(class: &str) -> Option<&'static Self> {
        // Asked of every class a value may be: one lookup, not a scan of the table.
        static BY_CLASS: LazyLock<FxHashMap<&str, &ContainerFamily>> = LazyLock::new(|| {
            ContainerFamily::TABLE
                .iter()
                .map(|r| (r.class, r))
                .collect()
        });
        BY_CLASS.get(class).copied()
    }

    /// Whether an instance of exactly `class` rejects every change its family's mutable ABC
    /// lists: an item store, a deletion, or a mutator method raises (`tuple`, `frozenset`,
    /// `types.MappingProxyType`).
    pub fn rejects_changes(class: &str) -> bool {
        Self::of(class).is_some_and(|r| {
            matches!(
                r.role,
                FamilyRole::Native { mutable: false } | FamilyRole::Implements { mutable: false }
            )
        })
    }

    /// The role of `class` in its family, if it has one.
    pub fn role_of(class: &str) -> Option<FamilyRole> {
        Self::of(class).map(|r| r.role)
    }

    /// The classes of `kind`'s family whose instances are values at `level`.
    pub fn within(kind: ContainerKind, level: FamilyLevel) -> impl Iterator<Item = &'static str> {
        (Self::TABLE.iter())
            .filter(move |r| r.kind == kind && level.admits(r.role))
            .map(|r| r.class)
    }

    /// The family and level a value annotated `class` is read at: the builtin's for the builtin
    /// and its alias, the ABC's for a read-only or mutable ABC. `None` for the other classes,
    /// whose values are of the class itself.
    pub fn level_of(class: &str) -> Option<(ContainerKind, FamilyLevel)> {
        let r = Self::of(class)?;
        let level = match r.role {
            FamilyRole::Builtin => FamilyLevel::Builtin,
            FamilyRole::Mutable => FamilyLevel::Mutable,
            FamilyRole::ReadOnly => FamilyLevel::ReadOnly,
            _ => return None,
        };
        Some((r.kind, level))
    }

    /// The family and level of `class` when it is a nominal container ABC: the read-only or the
    /// mutable ABC of a family, which defines no `__subclasshook__`, so an instance derives from
    /// it or from a class registered with it.
    pub fn nominal_abc(class: &str) -> Option<(ContainerKind, FamilyLevel)> {
        Self::level_of(class).filter(|(_, level)| *level != FamilyLevel::Builtin)
    }

    /// The read methods ([`crate::ReadKinds::methods`]) a standard-library class of the
    /// families binds whose code changes the object: a `defaultdict`'s `__missing__`, which an
    /// item read of a missing key runs, inserts the key.
    const CHANGING_READS: &[(&str, &str)] = &[
        ("collections.defaultdict", "__missing__"),
        ("typing.DefaultDict", "__missing__"),
    ];

    /// Whether `class` is a standard-library class of the families whose methods are Python code
    /// calling other methods by name (`Counter.most_common` calls `self.items()`, an ABC's
    /// `get` calls `self[key]`), so a subclass that defines any member can change the object in
    /// a read heki lists as the builtin's own: every class of the table but the builtins and the
    /// classes whose read methods are the interpreter's own ([`FamilyRole::Native`]).
    pub fn runs_python_methods(class: &str) -> bool {
        Self::of(class)
            .is_some_and(|r| !matches!(r.role, FamilyRole::Builtin | FamilyRole::Native { .. }))
    }

    /// The method of `methods` that `class` binds and whose code changes the object
    /// ([`Self::CHANGING_READS`]).
    pub fn changing_read(class: &str, methods: &[&str]) -> Option<&'static str> {
        (Self::CHANGING_READS.iter())
            .find(|(c, m)| *c == class && methods.contains(m))
            .map(|(_, m)| *m)
    }

    /// The builtin whose methods a method called on a value of `class` is read as: the builtin's
    /// own, its alias's, and its ABCs' (a `Mapping`'s `get` is a `dict`'s). Any other class of the
    /// family may add or change methods (`Counter.update` adds counts), so it has none.
    pub fn read_as_builtin(class: &str) -> Option<ContainerKind> {
        Self::level_of(class).map(|(kind, _)| kind)
    }
}

/// What keeps a function's results and hands the same object to every later call with the same
/// arguments (`MUT202`'s and `MUT114`'s producer). A local fact of the function's summary,
/// never propagated: callers read it through the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultCache {
    /// A decorator named `lru_cache` or `cache` (`ModuleDecls::decorator_is`): the body does not
    /// run on a call that finds its arguments kept, so the whole result is the kept object.
    Decorator,
    /// A container the function fills and reads back itself ([`crate::cache_flow::hand_memo`]).
    Memo(Box<crate::cache_flow::HandMemo>),
}

impl ResultCache {
    /// What a call's result shares with the object the cache keeps.
    pub fn shared(&self) -> Shared {
        match self {
            Self::Decorator => Shared::produced(true),
            Self::Memo(memo) => memo.shared,
        }
    }
}

/// A function whose results a cache keeps and hands to every later call with the same
/// arguments (`MUT114`'s exact producer), each a builtin container of one kind.
///
/// Kept by `functools.cache`, or by `functools.lru_cache` whose `maxsize` is left out, `None`,
/// or a literal number above 0, resolved through the module's imports, and otherwise decorated
/// only with `staticmethod` / `classmethod`; it takes a parameter besides a method's `self` /
/// `cls`, so the cache keys its results; and every return a run can reach hands out a builtin
/// container of one kind, established by its return annotation (R2) or by construction (a
/// display, a comprehension, `list(...)` / `dict(...)` / `set(...)` / `sorted(...)`,
/// `str.split`).
///
/// Or kept by a memo the function fills itself ([`Keeper::Memo`], [`memo_cached_result`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedResult {
    pub keeper: Keeper,
    pub kind: ContainerKind,
    /// Every returned value is built in the function as the builtin itself (a display, a
    /// comprehension, `list(...)`), not only named by the return annotation, which under R2
    /// admits a project subclass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keeper {
    LruCache,
    Cache,
    /// The container [`ResultCache::Memo`] names.
    Memo,
}

impl Keeper {
    /// The decorator that keeps the results; none for a memo the function fills.
    pub fn decorator(self) -> Option<&'static str> {
        match self {
            Self::LruCache => Some("functools.lru_cache"),
            Self::Cache => Some("functools.cache"),
            Self::Memo => None,
        }
    }
}

/// The [`CachedResult`] of a function whose every return hands out the object a memo it fills
/// keeps, from one container named as a cache or memo under one key
/// ([`crate::cache_flow::MemoFound::exact`]): decorated only as a cache may be, and its return
/// annotation names a container kind (R2). The value a call finding its key kept returns was
/// built by an earlier call or put there by other code, so construction establishes no kind.
pub(crate) fn memo_cached_result(f: &IrFunction, module: &ModuleDecls) -> Option<CachedResult> {
    let beside_cache = |d: &String| crate::decorators::is(d, module, |k| k.beside_cache);
    if !f.decorators.iter().all(beside_cache) {
        return None;
    }
    let resolve = |text: &str| module.resolve_dotted(text, false);
    let kind = annotated_kind(f.return_annotation.as_deref()?, &resolve)?;
    Some(CachedResult {
        keeper: Keeper::Memo,
        kind,
        built: false,
    })
}

/// The function's [`CachedResult`], when it is one. `module` describes the function's module,
/// and `type_of` is the class of a value's inferred type.
pub(crate) fn cached_result<'t>(
    f: &IrFunction,
    module: &ModuleDecls,
    defs: &FxHashMap<VarId, &Inst>,
    live: &crate::ownership::Live,
    type_of: impl Fn(VarId) -> Option<&'t str>,
) -> Option<CachedResult> {
    if !matches!(f.kind, heki_ir::FunctionKind::Sync)
        || crate::resolver::is_generator_function(f, module)
    {
        return None;
    }
    let keeper = cache_decorator(&f.decorators, module)?;
    let resolve = |text: &str| module.resolve_dotted(text, false);
    let receiver = f.owner_class_qualname.is_some()
        && !f.has_decorator(&["staticmethod"], heki_ast::Branches::Any);
    if f.params.len() <= usize::from(receiver) {
        return None;
    }
    let mut returned = Vec::new();
    for b in f.blocks.iter().filter(|b| live.block(b.id)) {
        match b.terminator {
            Terminator::Return(Some(v)) => returned.push(v),
            Terminator::Return(None) => return None,
            _ => {}
        }
    }
    if returned.is_empty() {
        return None;
    }
    let built = constructed_kind(f, defs, live, &returned, &resolve, type_of);
    let annotated = || {
        f.return_annotation
            .as_deref()
            .and_then(|a| annotated_kind(a, &resolve))
    };
    let kind = built.or_else(annotated)?;
    Some(CachedResult {
        keeper,
        kind,
        built: built.is_some(),
    })
}

/// The container kind a return annotation names as a whole (`dict[str, Any]`, `typing.List`),
/// not inside a union or `Optional`.
fn annotated_kind(text: &str, resolve: &impl Fn(&str) -> Option<String>) -> Option<ContainerKind> {
    let text = text.trim().trim_matches(|c| c == '"' || c == '\'');
    // The head names the whole annotation only when no `|` joins it to another at the top
    // level (`list[int] | dict[str, int]`).
    let mut depth = 0i32;
    let union = text.chars().any(|c| {
        depth += i32::from(c == '[') - i32::from(c == ']');
        c == '|' && depth == 0
    });
    if union {
        return None;
    }
    let head = text.split_once('[').map_or(text, |(h, _)| h).trim();
    match resolve(head)?.as_str() {
        "builtins.list" | "typing.List" | "typing_extensions.List" => Some(ContainerKind::List),
        "builtins.dict" | "typing.Dict" | "typing_extensions.Dict" => Some(ContainerKind::Dict),
        "builtins.set" | "typing.Set" | "typing_extensions.Set" => Some(ContainerKind::Set),
        _ => None,
    }
}

/// The one `functools` cache among the decorators of a function of `module`, when every other
/// one keeps the cache's results ([`crate::decorators::Decorator::beside_cache`]) and the cache
/// keeps results (no `maxsize` of the literal `0`). `@lru_cache` and `@lru_cache()` keep 128.
pub(crate) fn cache_decorator(decorators: &[String], module: &ModuleDecls) -> Option<Keeper> {
    let branches = functools_cache(decorators, module)?;
    // The cache keeps results when `maxsize` is left out (128), `None`, or a literal number
    // above 0; any other expression may be 0.
    let keeps = |args: Option<&str>| {
        cache_arguments(args)
            .filter_map(|(i, part)| {
                part.strip_prefix("maxsize")
                    .map_or((i == 0 && !part.contains('=')).then_some(part), |rest| {
                        rest.trim_start().strip_prefix('=').map(str::trim)
                    })
            })
            .all(|v| v == "None" || v.parse::<u64>().is_ok_and(|n| n > 0))
    };
    // A conditional cache names one decorator only when every branch is the same.
    let keeper = branches[0].0;
    (branches.iter())
        .all(|(k, args)| *k == keeper && keeps(args.as_deref()))
        .then_some(keeper)
}

/// Whether the `functools` cache of a function of `module` ([`cache_decorator`]) never evicts
/// what it keeps: `functools.cache`, or `functools.lru_cache` with `maxsize=None` and at most
/// `typed`. A bounded cache (`@lru_cache` keeps 128) may evict an entry before its key comes
/// again, and an unpacked argument may set any size.
pub(crate) fn unbounded_cache(decorators: &[String], module: &ModuleDecls) -> bool {
    functools_cache(decorators, module)
        .is_some_and(|branches| (branches.iter()).all(|(k, args)| unbounded(*k, args.as_deref())))
}

/// Whether one cache of [`unbounded_cache`], with the text of its arguments, never evicts.
fn unbounded(keeper: Keeper, args: Option<&str>) -> bool {
    let mut unbounded = keeper == Keeper::Cache;
    for (i, part) in cache_arguments(args) {
        let value = |name: &str| {
            let rest = part.strip_prefix(name)?.trim_start().strip_prefix('=')?;
            Some(rest.trim())
        };
        if value("maxsize") == Some("None") || i == 0 && part == "None" {
            unbounded = true;
        } else if !matches!(value("typed"), Some("True" | "False")) {
            return false;
        }
    }
    unbounded
}

/// Whether a function of `module` has a `functools` cache that keys its entries by value only:
/// `@cache`, or `@lru_cache` without `typed=True` (`f(1)` then returns what `f(True)` cached). A
/// `typed` argument that is no literal `False` may key by type, and so does an unpacked one.
pub(crate) fn untyped_cache(decorators: &[String], module: &ModuleDecls) -> bool {
    let untyped = |args: Option<&str>| {
        cache_arguments(args).all(|(i, part)| {
            let typed = part
                .strip_prefix("typed")
                .and_then(|rest| rest.trim_start().strip_prefix('='))
                .map(str::trim);
            match typed {
                Some(value) => value == "False",
                None => !part.starts_with('*') && (i != 1 || part == "False"),
            }
        })
    };
    // `maxsize=0` keeps nothing.
    cache_decorator(decorators, module).is_some()
        && functools_cache(decorators, module)
            .is_some_and(|branches| (branches.iter()).all(|(_, args)| untyped(args.as_deref())))
}

/// A `functools` cache with the text of its arguments.
type CacheBranch = (Keeper, Option<String>);

/// The one `functools` cache among the decorators of a function of `module`, when every other
/// decorator keeps the cache's results: each branch of a conditional one, which caches by its
/// own arguments on each path, so a claim needs every branch.
fn functools_cache(decorators: &[String], module: &ModuleDecls) -> Option<Vec<CacheBranch>> {
    let mut found = None;
    for d in decorators {
        let Some(branches) = cache_branches(d, module) else {
            if crate::decorators::is(d, module, |k| k.beside_cache) {
                continue;
            }
            return None;
        };
        if found.replace(branches).is_some() {
            return None;
        }
    }
    found
}

/// The branches of the decorator `text` of a function of `module`, when each is a `functools`
/// cache ([`heki_ast::decorator_uses`]).
fn cache_branches(text: &str, module: &ModuleDecls) -> Option<Vec<CacheBranch>> {
    (heki_ast::decorator_uses(text).into_iter())
        .map(|branch| {
            let (_, _, text) = branch?;
            let args = match text.split_once('(') {
                Some((_, rest)) => Some(rest.trim_end().strip_suffix(')')?.to_owned()),
                None => None,
            };
            let keeper = match module.decorator_symbol(&text).as_deref() {
                Some("functools.lru_cache") => Keeper::LruCache,
                Some("functools.cache") if args.is_none() => Keeper::Cache,
                _ => return None,
            };
            Some((keeper, args))
        })
        .collect()
}

/// The arguments of a cache decorator, by position, from the text inside its parentheses.
fn cache_arguments(args: Option<&str>) -> impl Iterator<Item = (usize, &str)> {
    args.into_iter()
        .flat_map(|a| a.split(','))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .enumerate()
}

/// The container kind every value in `returned` is built as, through copies and phis (along
/// the edges a run can take).
fn constructed_kind<'t>(
    f: &IrFunction,
    defs: &FxHashMap<VarId, &Inst>,
    live: &crate::ownership::Live,
    returned: &[VarId],
    resolve: &impl Fn(&str) -> Option<String>,
    type_of: impl Fn(VarId) -> Option<&'t str>,
) -> Option<ContainerKind> {
    let phis: FxHashMap<VarId, (heki_ir::BlockId, &PhiNode)> = f
        .blocks
        .iter()
        .flat_map(|b| b.phis.iter().map(move |p| (p.dst, (b.id, p))))
        .collect();
    // `list` / `dict` / `set` / `sorted` the module does not rebind.
    let builtin = |name: &str| resolve(name).is_none_or(|t| t == format!("builtins.{name}"));
    // The container an instruction builds, if any.
    let leaf_kind = |inst: &InstKind| match inst {
        InstKind::AllocBuiltin { kind, .. } => match kind {
            heki_ir::BuiltinKind::List => Some(ContainerKind::List),
            heki_ir::BuiltinKind::Dict => Some(ContainerKind::Dict),
            heki_ir::BuiltinKind::Set => Some(ContainerKind::Set),
            _ => None,
        },
        InstKind::DictLiteral { .. } => Some(ContainerKind::Dict),
        InstKind::Call { callee, .. } if builtin(callee) => match callee.as_str() {
            "list" | "sorted" => Some(ContainerKind::List),
            "dict" => Some(ContainerKind::Dict),
            "set" => Some(ContainerKind::Set),
            _ => None,
        },
        InstKind::MethodCall { recv, method, .. }
            if matches!(method.as_str(), "split" | "rsplit" | "splitlines")
                && matches!(type_of(*recv), Some("builtins.str" | "builtins.bytes")) =>
        {
            Some(ContainerKind::List)
        }
        _ => None,
    };
    // Through copies (their operand) and phis (the inputs along edges a run can take).
    let next = |var: VarId, out: &mut Vec<VarId>| {
        out.extend(defs.get(&var).into_iter().flat_map(|i| i.kind.operands()));
        out.extend(phis.get(&var).into_iter().flat_map(|(block, phi)| {
            phi.incoming
                .iter()
                .filter(move |(from, v)| *v != var && live.edge(*from, *block))
                .map(|(_, v)| *v)
        }));
    };
    let mut kind = None;
    let visit = |var: VarId| {
        let built = match defs.get(&var).map(|i| &i.kind) {
            Some(InstKind::Copy { .. }) => return Visit::Expand,
            None if phis.contains_key(&var) => return Visit::Expand,
            Some(inst) => leaf_kind(inst),
            None => None,
        };
        match built {
            Some(b) if kind.replace(b).is_none_or(|k| k == b) => Visit::Prune,
            _ => Visit::Stop(()),
        }
    };
    let budget = Budget::of_function("MUT114 cached container", f);
    let complete = reach(&budget, returned.iter().copied(), next, visit);
    complete.open_means(Some(())).map_or(kind, |()| None)
}

/// One read-only producer a returned value may come from: a declared `readonly-returns`
/// producer, or an `@lru_cache` function or a memo the function fills itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnOrigin {
    /// The declared producer or cached function the value comes from.
    pub producer: String,
    /// What the returned value shares, joined over the paths that return such a value.
    pub shared: Shared,
    /// Calls from this function down to the one that returns the producer's value.
    pub chain: SharedChain,
    /// What the returned value shares under each `readonly-returns` contract, joined over the
    /// paths that return such a value (empty for a cached function's result).
    #[serde(default, skip_serializing_if = "ContractSharing::is_empty")]
    pub contracts: ContractSharing,
    /// The tests of the function's inputs under which it returns the value, one alternative per
    /// way to it (the tests holding at the exits that return it, and the ones the calls below
    /// leave to the function's inputs): a call whose arguments decide every alternative against
    /// it does not get the value ([`ProtectedReturn::at_call`]). None: whatever is passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<MayGiven>,
}

impl ReturnOrigin {
    /// Join the value another path returns: what either shares, named by the shorter chain,
    /// returned where either is.
    fn join(&mut self, other: Self) {
        let shared = self.shared.join(other.shared);
        let contracts = self.contracts.join(&other.contracts);
        let when = match (self.when.take(), &other.when) {
            (Some(mut when), Some(other)) => {
                when.join(other);
                Some(when).filter(|w| !w.always())
            }
            _ => None,
        };
        if other.chain.len() < self.chain.len() {
            *self = other;
        }
        self.shared = shared;
        self.contracts = contracts;
        self.when = when;
    }

    fn join_some(&mut self, other: Option<Self>) {
        if let Some(other) = other {
            self.join(other);
        }
    }

    /// The value derived from this one by `step` (none when the step shares nothing of it).
    fn derived(&self, step: ReturnStep) -> Option<Self> {
        let shared = step.apply(self.shared);
        shared.any().then(|| Self {
            shared,
            contracts: self.contracts.apply(step),
            ..self.clone()
        })
    }
}

/// A function that may return (on some path) a value shared with a read-only producer's other
/// callers: a declared `readonly-returns` producer's or an `@lru_cache` function's result, or a
/// part of one, directly or through other such functions. Each rule keeps its own origin: a value
/// that is a declared producer's on one path and a cached one on another is both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedReturn {
    /// The `@lru_cache` function or memo the value may come from (`MUT114`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<ReturnOrigin>,
    /// The `readonly-returns` producer the value may come from (`MUT202`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<ReturnOrigin>,
}

impl ProtectedReturn {
    /// The result of the cached function `producer`, sharing `shared`.
    pub fn cached(producer: String, shared: Shared, chain: SharedChain) -> Self {
        let contracts = ContractSharing::default();
        let origin = ReturnOrigin {
            producer,
            shared,
            chain,
            contracts,
            when: None,
        };
        Self {
            cached: Some(origin),
            declared: None,
        }
    }

    /// The result of the declared producer `producer`, as the contracts naming it protect it.
    pub fn declared(producer: String, contracts: ContractSharing, chain: SharedChain) -> Self {
        let origin = ReturnOrigin {
            producer,
            shared: contracts.shared(),
            chain,
            contracts,
            when: None,
        };
        Self {
            cached: None,
            declared: Some(origin),
        }
    }

    pub fn origins(&self) -> impl Iterator<Item = &ReturnOrigin> {
        self.cached.iter().chain(&self.declared)
    }

    pub fn origins_mut(&mut self) -> impl Iterator<Item = &mut ReturnOrigin> {
        self.cached.iter_mut().chain(&mut self.declared)
    }

    /// The origin a single name stands for: the one with the shorter chain, the cached one on a
    /// tie.
    pub fn named(&self) -> Option<&ReturnOrigin> {
        self.origins()
            .reduce(|a, b| if b.chain.len() < a.chain.len() { b } else { a })
    }

    /// Join the value another path returns: each origin joined with the other path's.
    pub fn join(&mut self, other: Self) {
        let join = |slot: &mut Option<ReturnOrigin>, other: Option<ReturnOrigin>| match slot {
            Some(o) => o.join_some(other),
            None => *slot = other,
        };
        join(&mut self.cached, other.cached);
        join(&mut self.declared, other.declared);
    }

    /// Record in `slot` that the function returns, through `step`, the value `produced`
    /// describes (nothing when the step shares nothing of it).
    pub fn add(slot: &mut Option<Box<Self>>, produced: Self, step: ReturnStep) {
        let Some(found) = produced.derived(step) else {
            return;
        };
        match slot {
            Some(r) => r.join(found),
            None => *slot = Some(Box::new(found)),
        }
    }

    /// The value as a call gets it: each origin returned under the tests `at` gives in the
    /// caller's terms for the origin's [`ReturnOrigin::when`], without the origins the call rules
    /// out (none when it rules out every one).
    pub(crate) fn at_call(&self, at: impl Fn(Option<&MayGiven>) -> MayGiven) -> Option<Self> {
        let keep = |o: &Option<ReturnOrigin>| {
            let o = o.as_ref()?;
            let when = at(o.when.as_ref());
            (!when.never()).then(|| ReturnOrigin {
                when: Some(when).filter(|w| !w.always()),
                ..o.clone()
            })
        };
        let out = Self {
            cached: keep(&self.cached),
            declared: keep(&self.declared),
        };
        (out.cached.is_some() || out.declared.is_some()).then_some(out)
    }

    /// The value a call gets from its callee, at the call site that binds the callee as the
    /// [`crate::BoundCallee`] says: without the origins that its constant arguments, or the tests
    /// holding where it runs, rule out. A call whose site is not known keeps every origin.
    pub fn at_site(&self, bound: Option<(&crate::CallSite, &crate::BoundCallee)>) -> Option<Self> {
        let at = bound.map_or_else(crate::CallTests::default, |(site, bc)| {
            crate::CallTests::of_call(&bc.params, &site.guards)
        });
        self.at_call(|when| crate::guards::returned_given(when, &at, None, 0))
    }

    /// The value derived from this one by `step` (none when the step shares nothing of it).
    pub fn derived(&self, step: ReturnStep) -> Option<Self> {
        let derived = Self {
            cached: self.cached.as_ref().and_then(|o| o.derived(step)),
            declared: self.declared.as_ref().and_then(|o| o.derived(step)),
        };
        (derived.cached.is_some() || derived.declared.is_some()).then_some(derived)
    }
}

/// What a call of the project function `fqn` returns of read-only producers' values, the chains
/// starting below the call, and the tuple positions it returns them at. A `functools` cache's
/// result is the kept object as a whole, and a memo the function fills itself is its cached
/// result, next to what the function returns on its other paths (`MUT114`). A function a
/// `readonly-returns` contract names (`declared` gives the contracts) returns the contract's
/// value too (`MUT202`), whatever keeps its results. Each rule keeps its origin: where both
/// report a change, the report decides which one makes it, by the rules that run on the file
/// (`heki_rules::mut_rules`). Any other function returns what its summary says.
pub fn call_result<'s>(
    callee: Option<&'s crate::EffectSummary>,
    fqn: &str,
    declared: impl FnOnce() -> Option<ContractSharing>,
) -> (Option<ProtectedReturn>, Option<&'s ReturnedItems>) {
    let returned = callee.and_then(|s| s.returns_protected.as_deref());
    let cached = (callee.and_then(|s| s.result_cache.as_ref())).map(|cache| {
        let mut kept = ProtectedReturn::cached(fqn.to_owned(), cache.shared(), vec![]);
        // A decorator's cache hands out the kept object whatever the body returns. The body
        // of a function filling a memo runs on every call that misses it.
        if let (ResultCache::Memo(_), Some(r)) = (cache, returned) {
            kept.join(r.clone());
        }
        kept
    });
    if let Some(contracts) = declared() {
        let mut value = ProtectedReturn::declared(fqn.to_owned(), contracts, vec![]);
        value.cached = cached.and_then(|c| c.cached);
        return (Some(value), None);
    }
    match cached {
        Some(kept) => (Some(kept), None),
        None => (
            returned.cloned(),
            callee.and_then(|s| s.returned_items.as_deref()),
        ),
    }
}

/// The deepest nesting of tuple displays whose positions the return flow follows (`return a, (b, c)`
/// is two deep), the most elements of one display it follows, and the most positions and values at
/// positions one returned value keeps (docs/development.md "Analysis cost"): past them a position
/// is unknown, and nothing is reported from it.
pub const MAX_ITEM_DEPTH: usize = 3;
pub const MAX_ITEMS: usize = 8;
pub const MAX_ITEM_ENTRIES: usize = 32;

/// A position in nested fixed-length tuples: the index in the outermost tuple, then in the tuple
/// there, and so on. The root is the value itself.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ItemPath {
    len: u8,
    at: [u8; MAX_ITEM_DEPTH],
}

impl ItemPath {
    pub const ROOT: Self = Self {
        len: 0,
        at: [0; MAX_ITEM_DEPTH],
    };

    pub fn is_root(self) -> bool {
        self.len == 0
    }

    fn indices(&self) -> &[u8] {
        &self.at[..usize::from(self.len)]
    }

    /// The position `index` of the tuple here; none past [`MAX_ITEM_DEPTH`]. A position past
    /// [`MAX_ITEMS`] holds no known value: no tuple display that long is followed.
    pub fn child(self, index: usize) -> Option<Self> {
        let len = usize::from(self.len);
        if len == MAX_ITEM_DEPTH {
            return None;
        }
        let mut at = self.at;
        at[len] = u8::try_from(index).ok()?;
        Some(Self {
            len: self.len + 1,
            at,
        })
    }

    /// The outermost index and the position below it.
    fn split_first(self) -> Option<(usize, Self)> {
        let (first, rest) = self.indices().split_first()?;
        Some((usize::from(*first), Self::of(rest)?))
    }

    fn of(indices: &[u8]) -> Option<Self> {
        let mut at = [0; MAX_ITEM_DEPTH];
        at.get_mut(..indices.len())?.copy_from_slice(indices);
        let len = u8::try_from(indices.len()).ok()?;
        Some(Self { len, at })
    }

    /// `rest` at this position; none past the bounds.
    fn then(self, rest: Self) -> Option<Self> {
        let joined = [self.indices(), rest.indices()].concat();
        Self::of(&joined)
    }

    /// The position below `prefix` this one is at, when it is at or below `prefix`.
    fn below(self, prefix: Self) -> Option<Self> {
        let rest = self.indices().strip_prefix(prefix.indices())?;
        Self::of(rest)
    }

    /// The positions holding this one, outermost first, the root among them.
    fn holders(self) -> impl Iterator<Item = Self> {
        (0..self.len).map(move |len| {
            let mut at = [0; MAX_ITEM_DEPTH];
            let len_at = usize::from(len);
            at[..len_at].copy_from_slice(&self.at[..len_at]);
            Self { len, at }
        })
    }
}

/// The positions a value is read at, outermost first (`pair[1][0]` and `_, (x, _) = pair` read
/// `pair` at `[1][0]`), with how each level reads: target unpacking or a constant subscript,
/// whether the index counts from the end (`pair[-1]`, the targets after a starred one), whether
/// it is computed at run time (`pair[i]`, an iteration, an item of a slice whose bounds are not
/// constants), and the constant slice it reads an item of (`pair[1:][0]`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Projection {
    /// The index of each level; one counted from the end holds its distance from the end.
    path: ItemPath,
    /// Bit `k`: level `k` is target unpacking ([`ReturnStep::TARGET_ITEM`]), else a constant
    /// subscript ([`ReturnStep::ELEMENT`]).
    unpacked: u8,
    /// Bit `k`: level `k` counts from the end; the tuple's length decides its position.
    #[serde(default)]
    from_end: u8,
    /// Bit `k`: level `k` reads an element at an index computed at run time, which a tuple
    /// display answers with each of its elements. Only while a value is walked back from a
    /// return: [`Projection::cut_at_computed`] ends a read there before it is kept.
    #[serde(default)]
    computed: u8,
    /// Per level: the constant slice whose item the level reads; its index is then a position
    /// of the slice, which the tuple's length turns into one of the tuple.
    #[serde(default)]
    slices: [Option<ConstSlice>; MAX_ITEM_DEPTH],
}

/// A slice whose bounds and step are integer constants or left out (`t[1:]`, `t[-2:]`,
/// `t[::-1]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConstSlice {
    start: Option<i32>,
    stop: Option<i32>,
    step: i32,
}

impl ConstSlice {
    /// The slice the index of a `SubscriptLoad` with `is_slice` is, when each of its bounds and
    /// its step is an integer constant or left out (a step of zero raises).
    pub fn of(shape: &FnShape<'_>, index: VarId) -> Option<Self> {
        // A slice passes the tuple of its three bounds (`None` where one is left out).
        let parts: [VarId; 3] = shape.inst(index)?.kind.operands().try_into().ok()?;
        let bound = |v: VarId| -> Option<Option<i32>> {
            let v = shape.copy_root(v);
            if let Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            }) = shape.inst(v).map(|i| &i.kind)
            {
                return Some(None);
            }
            i32::try_from(shape.int_const(v)?).ok().map(Some)
        };
        let [start, stop, step] = parts.map(bound);
        let step = step?.unwrap_or(1);
        (step != 0).then_some(Self {
            start: start?,
            stop: stop?,
            step,
        })
    }

    /// The positions of a tuple of `len` elements the slice holds, in its order (Python's
    /// `range(*slice.indices(len))`).
    pub fn positions(self, len: usize) -> impl Iterator<Item = usize> {
        let len = i64::try_from(len).unwrap_or(i64::MAX);
        let step = i64::from(self.step);
        let (lower, upper) = if step > 0 { (0, len) } else { (-1, len - 1) };
        let clamp = |bound: Option<i32>, left_out: i64| match bound.map(i64::from) {
            None => left_out,
            Some(b) if b < 0 => (b + len).max(lower),
            Some(b) => b.min(upper),
        };
        let (first, last) = if step > 0 {
            (lower, upper)
        } else {
            (upper, lower)
        };
        let start = clamp(self.start, first);
        let stop = clamp(self.stop, last);
        std::iter::successors(Some(start), move |i| Some(i + step))
            .take_while(move |i| if step > 0 { *i < stop } else { *i > stop })
            .filter_map(|i| usize::try_from(i).ok())
    }

    /// The position of a tuple of `len` elements (`None`: unknown) that the item `index`
    /// (negative: counted from the end) of this slice of it is; none when the length is unknown
    /// or the index is past the slice's bounds.
    fn position(self, index: i64, len: Option<usize>) -> Option<usize> {
        let held: Vec<usize> = self.positions(len?).collect();
        held.get(resolve_index(index, Some(held.len()))?).copied()
    }
}

/// The position `index` (negative: counted from the end) reads of a tuple of `len` elements
/// (`None`: unknown); none when the index counts from the end past the start or the length is
/// unknown. A position past the end holds nothing.
pub fn resolve_index(index: i64, len: Option<usize>) -> Option<usize> {
    if index >= 0 {
        return usize::try_from(index).ok();
    }
    len?.checked_sub(usize::try_from(index.unsigned_abs()).ok()?)
}

impl Projection {
    pub const NONE: Self = Self {
        path: ItemPath::ROOT,
        unpacked: 0,
        from_end: 0,
        computed: 0,
        slices: [None; MAX_ITEM_DEPTH],
    };

    fn level_step(self, level: usize) -> ReturnStep {
        if self.unpacked & (1 << level) != 0 {
            ReturnStep::TARGET_ITEM
        } else {
            ReturnStep::ELEMENT
        }
    }

    fn level_index(self, level: usize, index: usize) -> i64 {
        let index = i64::try_from(index).unwrap_or(i64::MAX);
        if self.from_end & (1 << level) != 0 {
            -index
        } else {
            index
        }
    }

    /// Each level: its index (negative: counted from the end), the constant slice it reads an
    /// item of, and its step, outermost first. None of them is computed
    /// ([`Projection::cut_at_computed`]).
    pub fn levels(self) -> impl Iterator<Item = (i64, Option<ConstSlice>, ReturnStep)> {
        debug_assert_eq!(self.computed, 0);
        (self.path.indices().to_vec().into_iter().enumerate()).map(move |(level, index)| {
            let index = self.level_index(level, usize::from(index));
            (index, self.slices[level], self.level_step(level))
        })
    }

    /// The read at `index` (negative: counted from the end; none: computed at run time) by `step`
    /// (as [`subscript_step`] gives it for an item that is no slice), then this one; none past
    /// the bounds.
    fn after_read(self, index: Option<i64>, step: ReturnStep) -> Option<Self> {
        debug_assert!(step == ReturnStep::TARGET_ITEM || step == ReturnStep::ELEMENT);
        let distance = usize::try_from(index.unwrap_or(0).unsigned_abs()).ok()?;
        let path = ItemPath::ROOT.child(distance)?.then(self.path)?;
        let unpacked = self.unpacked << 1 | u8::from(step == ReturnStep::TARGET_ITEM);
        let from_end = self.from_end << 1 | u8::from(index.is_some_and(|i| i < 0));
        let computed = self.computed << 1 | u8::from(index.is_none());
        let mut slices = [None; MAX_ITEM_DEPTH];
        slices[1..].copy_from_slice(&self.slices[..MAX_ITEM_DEPTH - 1]);
        Some(Self {
            path,
            unpacked,
            from_end,
            computed,
            slices,
        })
    }

    /// What this reads of a value holding another value's items (`copy`: the step from the other
    /// value to it), read of the other value: of a constant slice (`slice`), the outermost index
    /// becomes the same index of the slice; of a slice of other bounds or a display unpacking
    /// others (`[*xs]`), whose positions the walk does not follow, an index computed at run time.
    /// None when this reads the holding value itself.
    fn through_copy(self, copy: ReturnStep, slice: Option<ConstSlice>) -> Option<Self> {
        let outer = self.level_step(0).after(copy);
        let (index, _, rest) = self.split_first()?;
        // A slice of a slice is read as a slice of other bounds.
        let slice = slice.filter(|_| self.slices[0].is_none());
        let index = index.filter(|_| slice.is_some());
        let mut read = rest.after_read(index, outer)?;
        read.slices[0] = slice;
        Some(read)
    }

    /// The outermost read (none: computed at run time), the constant slice it reads an item of,
    /// and the reads after it.
    fn split_first(self) -> Option<(Option<i64>, Option<ConstSlice>, Self)> {
        let (index, path) = self.path.split_first()?;
        let index = (self.computed & 1 == 0).then(|| self.level_index(0, index));
        let mut slices = [None; MAX_ITEM_DEPTH];
        slices[..MAX_ITEM_DEPTH - 1].copy_from_slice(&self.slices[1..]);
        Some((
            index,
            self.slices[0],
            Self {
                path,
                unpacked: self.unpacked >> 1,
                from_end: self.from_end >> 1,
                computed: self.computed >> 1,
                slices,
            },
        ))
    }

    /// The step of each level, outermost first.
    fn level_steps(self) -> impl Iterator<Item = ReturnStep> {
        (0..self.path.indices().len()).map(move |level| self.level_step(level))
    }

    /// The step from the value to what this reads of it where no tuple display decides a level:
    /// each level an item or an element of the one before.
    fn collapsed(self) -> ReturnStep {
        (self.level_steps()).fold(ReturnStep::ITSELF, |acc, step| step.after(acc))
    }

    /// The reads before the first computed level, and the step from what they read to what this
    /// reads: a callee's tuples are read by position only up to there, and the rest is an item or
    /// an element of whatever the position holds.
    fn cut_at_computed(self) -> (Self, ReturnStep) {
        if self.computed == 0 {
            return (self, ReturnStep::ITSELF);
        }
        let cut = self.computed.trailing_zeros() as usize;
        let mask = (1u8 << cut) - 1;
        let mut at = self.path.at;
        at[cut..].fill(0);
        let mut slices = self.slices;
        slices[cut..].fill(None);
        let kept = Self {
            path: ItemPath {
                len: u8::try_from(cut).unwrap_or(0),
                at,
            },
            unpacked: self.unpacked & mask,
            from_end: self.from_end & mask,
            computed: 0,
            slices,
        };
        let rest = (self.level_steps().skip(cut)).fold(ReturnStep::ITSELF, |acc, s| s.after(acc));
        (kept, rest)
    }
}

/// How a function's returned value holds one of the function's values (a call's result, a
/// producer's value): what it reads of the value (`read`), derived by `step`, at the position
/// `into` of the returned value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ItemFlow {
    pub read: Projection,
    pub into: ItemPath,
    pub step: ReturnStep,
    /// The function's exits the value reaches the returned value through ([`crate::ExitTests`]
    /// bits; none set: not known).
    #[serde(default)]
    pub exits: u64,
}

/// What the fixed-length tuples a function returns hold at each position (`MUT114` / `MUT202`
/// return flow by position): where an exit returns a tuple display, and what the value an exit has
/// at a position shares. [`EffectSummary::returns_protected`](crate::EffectSummary) is the value
/// of the other exits; a read at a position of a value that may be a tuple there reads the tuples'
/// position, and the value of an exit returning something else only as
/// [`position_reads_other_values`] says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReturnedItems {
    /// The positions where some exit has a tuple display, sorted, with every position holding one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tuples: Vec<ItemPath>,
    /// The length of the tuple displays at each position, sorted by position: one length, or
    /// [`SEVERAL_LENGTHS`] where displays of different lengths are. A position counted from the
    /// end reads a tuple of one known length only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lengths: Vec<(ItemPath, u8)>,
    /// What the values at positions share, sorted by position, joined over the exits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<(ItemPath, ProtectedReturn)>,
    /// Past [`MAX_ITEM_ENTRIES`]: the value is a tuple, and no position of it is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

/// [`ReturnedItems::lengths`] where tuple displays of different lengths (or one past `u8`) are.
const SEVERAL_LENGTHS: u8 = u8::MAX;

impl ReturnedItems {
    pub fn is_tuple(&self, at: ItemPath) -> bool {
        self.open || self.tuples.binary_search(&at).is_ok()
    }

    /// The position `index` (negative: counted from the end, [`resolve_index`]) of the tuple at
    /// `at`; none past the bounds.
    pub fn position(&self, at: ItemPath, index: i64) -> Option<ItemPath> {
        self.sliced_position(at, None, index)
    }

    /// The position `index` of the constant slice `slice` (none: of the tuple itself) of the
    /// tuple at `at`; none past the bounds, and for a slice of a tuple of no one known length.
    pub fn sliced_position(
        &self,
        at: ItemPath,
        slice: Option<ConstSlice>,
        index: i64,
    ) -> Option<ItemPath> {
        let len = (self.lengths.binary_search_by_key(&at, |(p, _)| *p).ok())
            .map(|i| usize::from(self.lengths[i].1))
            .filter(|len| *len != usize::from(SEVERAL_LENGTHS));
        let index = match slice {
            Some(slice) => slice.position(index, len)?,
            None => resolve_index(index, len)?,
        };
        at.child(index)
    }

    /// What the value at `at` shares, unless a tuple display is there on every exit.
    pub fn at(&self, at: ItemPath) -> Option<&ProtectedReturn> {
        let i = self.shared.binary_search_by_key(&at, |(p, _)| *p).ok()?;
        Some(&self.shared[i].1)
    }

    pub fn has_shared(&self) -> bool {
        !self.shared.is_empty()
    }

    fn give_up(&mut self) {
        *self = Self {
            open: true,
            ..Self::default()
        };
    }

    /// Give up past [`MAX_ITEM_ENTRIES`].
    fn bound(&mut self) {
        if self.tuples.len() + self.shared.len() > MAX_ITEM_ENTRIES {
            self.give_up();
        }
    }

    /// Record a tuple display of `len` elements at `at` (and a tuple at every position holding it).
    pub fn mark_display(&mut self, at: ItemPath, len: usize) {
        self.mark(at);
        if !self.open {
            self.add_length(at, u8::try_from(len).unwrap_or(SEVERAL_LENGTHS));
        }
    }

    fn add_length(&mut self, at: ItemPath, len: u8) {
        match self.lengths.binary_search_by_key(&at, |(p, _)| *p) {
            Ok(i) if self.lengths[i].1 != len => self.lengths[i].1 = SEVERAL_LENGTHS,
            Ok(_) => {}
            Err(i) => self.lengths.insert(i, (at, len)),
        }
    }

    /// Record a tuple at `at` (and at every position holding it).
    fn mark(&mut self, at: ItemPath) {
        if self.open {
            return;
        }
        for p in at.holders().chain([at]) {
            if let Err(i) = self.tuples.binary_search(&p) {
                self.tuples.insert(i, p);
            }
        }
        self.bound();
    }

    /// Record that the value at `at`, a position below the root, is, through `step`, the value
    /// `produced` describes.
    pub fn add(&mut self, at: ItemPath, produced: &ProtectedReturn, step: ReturnStep) {
        debug_assert!(
            !at.is_root(),
            "the root is `EffectSummary::returns_protected`"
        );
        if let Some(parent) = at.holders().last() {
            self.mark(parent);
        }
        if let Some(found) = produced.derived(step).filter(|_| !self.open) {
            match self.shared.binary_search_by_key(&at, |(p, _)| *p) {
                Ok(i) => self.shared[i].1.join(found),
                Err(i) => self.shared.insert(i, (at, found)),
            }
            self.bound();
        }
    }

    /// Put what `other` holds below its position `from` at the position `into`, each value named as
    /// `relabel` gives it (a caller prefixes its call to the chain), or left out.
    fn place(
        &mut self,
        other: &Self,
        from: ItemPath,
        into: ItemPath,
        relabel: &dyn Fn(&ProtectedReturn) -> Option<ProtectedReturn>,
    ) {
        if other.open {
            self.give_up();
            return;
        }
        for t in &other.tuples {
            if let Some(at) = t.below(from).and_then(|rest| into.then(rest)) {
                self.mark(at);
            }
        }
        for (t, len) in &other.lengths {
            if let Some(at) = t.below(from).and_then(|rest| into.then(rest)) {
                self.add_length(at, *len);
            }
        }
        for (p, shared) in &other.shared {
            let rest = p.below(from).filter(|rest| !rest.is_root());
            if let Some(at) = rest.and_then(|rest| into.then(rest))
                && let Some(shared) = relabel(shared)
            {
                self.add(at, &shared, ReturnStep::ITSELF);
            }
        }
    }

    /// A value that may be either: the positions of both, what either shares at each.
    pub fn join(&mut self, other: &Self) {
        self.place(other, ItemPath::ROOT, ItemPath::ROOT, &|r| Some(r.clone()));
    }

    /// Zero the spans of the chains (`EffectSummary::without_locations`).
    pub fn without_locations(&mut self) {
        for (_, r) in &mut self.shared {
            r.origins_mut()
                .for_each(|o| crate::zero_hop_spans(&mut o.chain));
        }
    }
}

/// Record in `root` and `items` (a function's returned value) that the function returns, along
/// `flow`, the value that `produced` and `produced_items` describe (a callee's returned value, a
/// producer's result): what it holds at `flow.read`, derived by `flow.step`, at `flow.into`. A read
/// at a position of a tuple reads the tuple's position, joined, as [`position_reads_other_values`]
/// says, with the value of the exits returning something else derived by the read's step; one where
/// no tuple is derives the value by the step. A position past the bounds is unknown: nothing is
/// read of the tuple there, and a returned value read through it has unknown positions. Each value
/// moved is named as `relabel` gives it, which leaves out what the flow's exits do not return.
pub fn returned_into(
    root: &mut Option<Box<ProtectedReturn>>,
    items: &mut Option<Box<ReturnedItems>>,
    produced: Option<&ProtectedReturn>,
    produced_items: Option<&ReturnedItems>,
    flow: ItemFlow,
    relabel: &dyn Fn(&ProtectedReturn) -> Option<ProtectedReturn>,
) {
    let mut value = produced.cloned();
    let mut tuple = produced_items.map(|t| (t, ItemPath::ROOT));
    for (index, slice, step) in flow.read.levels() {
        let Some((t, at)) = tuple.filter(|(t, at)| t.is_tuple(*at)) else {
            value = value.and_then(|v| v.derived(step));
            tuple = None;
            continue;
        };
        let other = (value.take())
            .filter(|_| position_reads_other_values(step))
            .and_then(|v| v.derived(step));
        tuple = (t.sliced_position(at, slice, index))
            .filter(|_| !t.open)
            .map(|below| (t, below));
        let Some((_, below)) = tuple else {
            if flow.step == ReturnStep::ITSELF {
                items.get_or_insert_default().give_up();
            }
            value = other;
            continue;
        };
        value = match (t.at(below).cloned(), other) {
            (Some(mut v), Some(other)) => {
                v.join(other);
                Some(v)
            }
            (v, other) => v.or(other),
        };
    }
    if let Some(v) = value.and_then(|v| relabel(&v)) {
        if flow.into.is_root() {
            ProtectedReturn::add(root, v, flow.step);
        } else {
            items.get_or_insert_default().add(flow.into, &v, flow.step);
        }
    }
    if flow.step == ReturnStep::ITSELF
        && let Some((t, at)) = tuple
        && (t.open || t.is_tuple(at))
    {
        items
            .get_or_insert_default()
            .place(t, at, flow.into, relabel);
    }
}

/// What a function returns of its values ([`returned_values`]).
#[derive(Debug, Default)]
pub(crate) struct Returned {
    /// For each value the result may derive from without a deep copy, the step from it to the
    /// returned value, joined over the paths that return it, a read at a position that meets no
    /// tuple display taken as the item or element it is.
    pub steps: FxHashMap<VarId, ReturnStep>,
    /// For each value of `steps`, the exits whose returned value it is ([`crate::ExitTests`] bits).
    pub step_exits: FxHashMap<VarId, u64>,
    /// The block of each exit returning a value, by its bit (at most
    /// [`crate::ExitTests::MAX_EXITS`]).
    pub exits: Vec<heki_ir::BlockId>,
    /// The bits of every exit returning a value.
    pub all_exits: u64,
    /// Every flow of each value that the returned value holds at a position or reads at one.
    pub flows: FxHashMap<VarId, Vec<ItemFlow>>,
    /// The positions where the function returns tuple displays.
    pub tuples: ReturnedItems,
}

/// What a function's result may derive from without a deep copy ([`Returned`]). The walk goes back
/// from every `return v` a run can reach (`live`), through copies, phis (along the edges a run can
/// take), attribute and item loads, iterations, and the derivations `derive` reports for an
/// instruction (a call's receiver and first argument); it does not pass a deep copy, and a
/// generator's or coroutine's caller gets a generator or a coroutine, never the returned value,
/// so neither is walked. Each value is walked with the position it is read at (constant
/// subscripts, from the start or the end, and target unpacking, which a tuple display answers with
/// one of its elements) and the position of the returned value it is at (the elements of a
/// returned tuple display, which a copy or a phi keeps), within [`MAX_ITEM_DEPTH`], [`MAX_ITEMS`]
/// and [`MAX_ITEM_ENTRIES`]; anything else takes the read as the item or element it is, as a value
/// with no position, and a tuple display read so (`t[i]`, an iteration, an item of a slice or of
/// `[*t]`) holds it in any element.
pub(crate) fn returned_values<'t>(
    shape: &FnShape<'_>,
    defs: &FxHashMap<VarId, &Inst>,
    live: &crate::ownership::Live,
    derive: impl Fn(&InstKind) -> Vec<(VarId, Derivation)>,
    type_of: impl Fn(VarId) -> Option<&'t str>,
) -> Returned {
    type State = (VarId, Projection, ItemPath);
    let f = shape.f;
    let mut out = Returned::default();
    if !matches!(f.kind, heki_ir::FunctionKind::Sync) {
        return out;
    }
    // Each value with the step to the returned value and the exits it reaches it through.
    let mut seen: FxHashMap<State, (ReturnStep, u64)> = FxHashMap::default();
    let mut work: Vec<(State, ReturnStep, u64)> = Vec::new();
    for b in f.blocks.iter().filter(|b| live.block(b.id)) {
        if let Terminator::Return(Some(v)) = b.terminator {
            let exit = out.exits.len().min(crate::ExitTests::MAX_EXITS);
            if exit < crate::ExitTests::MAX_EXITS {
                out.exits.push(b.id);
            }
            let state = (v, Projection::NONE, ItemPath::ROOT);
            out.all_exits |= 1 << exit;
            work.push((state, ReturnStep::ITSELF, 1 << exit));
        }
    }
    let mut phis: Option<FxHashMap<VarId, (heki_ir::BlockId, &PhiNode)>> = None;
    while let Some((state, step, exits)) = work.pop() {
        let (step, exits) = match seen.get(&state) {
            Some(&(old, old_exits)) if old.join(step) == old && old_exits | exits == old_exits => {
                continue;
            }
            Some(&(old, old_exits)) => (old.join(step), old_exits | exits),
            None => (step, exits),
        };
        seen.insert(state, (step, exits));
        let (var, read, into) = state;
        let Some(inst) = defs.get(&var) else {
            let phis = phis.get_or_insert_with(|| {
                f.blocks
                    .iter()
                    .flat_map(|b| b.phis.iter().map(move |p| (p.dst, (b.id, p))))
                    .collect()
            });
            if let Some((block, phi)) = phis.get(&var) {
                work.extend(
                    phi.incoming
                        .iter()
                        .filter(|(from, v)| *v != var && live.edge(*from, *block))
                        .map(|(_, v)| ((*v, read, into), step, exits)),
                );
            }
            continue;
        };
        // A copy passes the position on, a tuple display answers it, a constant subscript reads
        // one more, and a slice or a display unpacking others moves the outermost one to an index
        // computed at run time.
        let positional = match &inst.kind {
            InstKind::Copy { src, .. } => {
                work.push(((*src, read, into), step, exits));
                true
            }
            InstKind::AllocBuiltin {
                kind: heki_ir::BuiltinKind::Tuple,
                elems,
                ..
            } if !elems.iter().any(|v| f.is_unpacked(*v)) => {
                if let Some((index, slice, rest)) = read.split_first() {
                    // An index computed at run time may be any element (of the slice read), and
                    // what is read below it is read of each.
                    let held: Vec<usize> = match slice {
                        Some(slice) => slice.positions(elems.len()).collect(),
                        None => (0..elems.len()).collect(),
                    };
                    let at = index.map(|i| resolve_index(i, Some(held.len())));
                    let chosen = (held.iter().enumerate())
                        .filter(|(i, _)| at.is_none_or(|a| a == Some(*i)))
                        .filter_map(|(_, position)| elems.get(*position));
                    work.extend(chosen.map(|elem| ((*elem, rest, into), step, exits)));
                } else {
                    // The value at `into` may be the tuple itself (`step.from_object`), or an
                    // element of it or a value below one (`step.from_elements`: `t[i]`, an
                    // iteration). Each part follows more as the step joins more, so the order the
                    // exits are walked in does not change what is found.
                    if step.from_object && !out.tuples.open {
                        out.tuples.mark_display(into, elems.len());
                        let followed = !out.tuples.open && elems.len() <= MAX_ITEMS;
                        for (index, elem) in elems.iter().enumerate().filter(|_| followed) {
                            if let Some(at) = into.child(index) {
                                let state = (*elem, Projection::NONE, at);
                                work.push((state, ReturnStep::ITSELF, exits));
                            }
                        }
                    }
                    if step.from_elements {
                        for elem in elems {
                            let state = (*elem, Projection::NONE, into);
                            work.push((state, ReturnStep::TARGET_ITEM, exits));
                        }
                    }
                }
                true
            }
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } => {
                let derived = subscript_step(shape, inst, type_of(*obj));
                let read = read.after_read(shape.int_const(*index), derived);
                read.map(|read| work.push(((*obj, read, into), step, exits)))
                    .is_some()
            }
            // A slice holds the items of another value, at the positions its bounds give when
            // they are constants; a display that only unpacks others (`[*xs]`, `_, *rest = xs`)
            // at positions this walk does not follow.
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: true,
                ..
            } => {
                let copy = subscript_step(shape, inst, type_of(*obj));
                let read = read.through_copy(copy, ConstSlice::of(shape, *index));
                read.map(|read| work.push(((*obj, read, into), step, exits)))
                    .is_some()
            }
            InstKind::AllocBuiltin {
                kind:
                    heki_ir::BuiltinKind::List | heki_ir::BuiltinKind::Tuple | heki_ir::BuiltinKind::Set,
                ..
            } if !display_copies(f, &inst.kind).is_empty() => {
                let read = read.through_copy(ReturnStep::SHALLOW_COPY, None);
                for &copied in display_copies(f, &inst.kind) {
                    work.extend(read.map(|read| ((copied, read, into), step, exits)));
                }
                read.is_some()
            }
            // An element of an iteration is at an index computed at run time.
            InstKind::IterNext { iter, .. } => {
                let read = read.after_read(None, ReturnStep::ELEMENT);
                read.map(|read| work.push(((*iter, read, into), step, exits)))
                    .is_some()
            }
            InstKind::MakeIter { iterable, .. } => {
                work.push(((*iterable, read, into), step, exits));
                true
            }
            _ => false,
        };
        if positional {
            continue;
        }
        // No tuple display answers the read here: the value read is an item or an element.
        let step = step.after(read.collapsed());
        let mut push = |operand: VarId, s: ReturnStep| {
            work.push(((operand, Projection::NONE, into), step.after(s), exits));
        };
        match &inst.kind {
            InstKind::IterNext { iter, .. } => push(*iter, ReturnStep::ELEMENT),
            InstKind::AttrLoad { obj, .. } => push(*obj, ReturnStep::ELEMENT),
            InstKind::SubscriptLoad { obj, .. } => {
                push(*obj, subscript_step(shape, inst, type_of(*obj)));
            }
            InstKind::DictLiteral { .. } | InstKind::AllocBuiltin { .. } => {
                for copied in display_copies(f, &inst.kind) {
                    push(*copied, ReturnStep::SHALLOW_COPY);
                }
            }
            // A call's result derives from its receiver or first argument when it copies or
            // views it; `derive` reports nothing for any other instruction.
            kind => {
                for (operand, derivation) in derive(kind) {
                    if let Derivation::Step(s) = derivation {
                        push(operand, s);
                    }
                }
            }
        }
    }
    let mut flows: FxHashMap<VarId, Vec<ItemFlow>> = FxHashMap::default();
    for (&(var, read, into), &(step, exits)) in &seen {
        if into.is_root() {
            let whole = step.after(read.collapsed());
            (out.steps.entry(var))
                .and_modify(|s| *s = s.join(whole))
                .or_insert(whole);
            *out.step_exits.entry(var).or_default() |= exits;
        }
        let (read, rest) = read.cut_at_computed();
        let step = step.after(rest);
        let flow = ItemFlow {
            read,
            into,
            step,
            exits,
        };
        flows.entry(var).or_default().push(flow);
    }
    flows.retain(|_, fs| {
        fs.iter()
            .any(|f| f.read != Projection::NONE || !f.into.is_root())
    });
    for fs in flows.values_mut() {
        fs.sort_unstable();
        fs.dedup();
    }
    out.flows = flows;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STEPS: [ReturnStep; 4] = [
        ReturnStep::ITSELF,
        ReturnStep::ELEMENT,
        ReturnStep::TARGET_ITEM,
        ReturnStep::SHALLOW_COPY,
    ];

    fn shared(object: bool, elements: bool) -> Shared {
        Shared { object, elements }
    }

    /// The states a forward `MUT202` value can be in: a shallow producer's result, a deep one's,
    /// and a shallow copy of a deep one (a shared object never has unshared parts below a
    /// shallow copy).
    const STATES: [(bool, bool); 3] = [(true, false), (true, true), (false, true)];

    #[test]
    fn steps_match_the_forward_transfer() {
        for (object, elements) in STATES {
            let s = shared(object, elements);
            // An attribute or item is shared when the values below are.
            assert_eq!(ReturnStep::ELEMENT.apply(s), shared(elements, elements));
            // Unpacking keeps a shared object, else reads an element.
            let unpacked = if object { s } else { shared(true, true) };
            assert_eq!(ReturnStep::TARGET_ITEM.apply(s), unpacked);
            // A shallow copy is new; what it holds stays shared.
            assert_eq!(ReturnStep::SHALLOW_COPY.apply(s), shared(false, elements));
            assert_eq!(ReturnStep::ITSELF.apply(s), s);
        }
        assert!(
            !ReturnStep::SHALLOW_COPY
                .apply(Shared::produced(false))
                .any()
        );
    }

    #[test]
    fn composition_and_join_agree_with_applying_in_turn() {
        for first in ALL_STEPS {
            for second in ALL_STEPS {
                for (object, elements) in STATES {
                    let s = shared(object, elements);
                    assert_eq!(
                        second.after(first).apply(s),
                        second.apply(first.apply(s)),
                        "{first:?} then {second:?} on {s:?}"
                    );
                    assert_eq!(
                        first.join(second).apply(s),
                        first.apply(s).join(second.apply(s)),
                        "{first:?} or {second:?} on {s:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_join_keeps_the_shorter_chain_and_both_sharings() {
        let hop = |callee: &str| {
            std::sync::Arc::new(crate::CallHop {
                caller: crate::FuncKey {
                    module: "m".into(),
                    qualname: "f".into(),
                },
                callee: callee.into(),
                span: heki_ast::Span { start: 0, end: 1 },
                path: "m.py".into(),
            })
        };
        let deep = ContractSharing::produced([(1, true)]).apply(ReturnStep::SHALLOW_COPY);
        let mut long =
            ProtectedReturn::declared("m.deep".into(), deep, vec![hop("m.a"), hop("m.deep")]);
        let flat = ContractSharing::produced([(1, true), (0, false)]);
        long.join(ProtectedReturn::declared(
            "m.flat".into(),
            flat,
            vec![hop("m.flat")],
        ));
        let cached = ProtectedReturn::cached("m.kept".into(), shared(true, true), vec![]);
        long.join(cached.clone());
        assert_eq!(long.cached, cached.cached);
        let long = long.declared.unwrap();
        assert_eq!(long.producer, "m.flat");
        assert_eq!(long.shared, shared(true, true));
        assert_eq!(long.chain.len(), 1);
        assert_eq!(
            long.contracts,
            ContractSharing(vec![(0, shared(true, false)), (1, shared(true, true))])
        );
        assert_eq!(long.contracts.places(|s| !s.elements), [0]);
    }

    /// `list(range(len))[start:stop:step]` in CPython.
    #[test]
    fn constant_slices_hold_the_positions_python_gives() {
        type Case = (Option<i32>, Option<i32>, i32, usize, &'static [usize]);
        let cases: [Case; 12] = [
            (Some(1), None, 1, 2, &[1]),
            (None, Some(1), 1, 2, &[0]),
            (Some(-2), None, 1, 3, &[1, 2]),
            (Some(5), None, 1, 3, &[]),
            (None, Some(-5), 1, 3, &[]),
            (Some(1), None, 2, 4, &[1, 3]),
            (None, None, -1, 3, &[2, 1, 0]),
            (Some(10), None, -1, 3, &[2, 1, 0]),
            (Some(-5), None, -1, 3, &[]),
            (None, Some(-2), -1, 4, &[3]),
            (Some(1), Some(-10), -1, 3, &[1, 0]),
            (None, None, -1, 0, &[]),
        ];
        for (start, stop, step, len, held) in cases {
            let slice = ConstSlice { start, stop, step };
            let positions: Vec<usize> = slice.positions(len).collect();
            assert_eq!(positions, held, "{slice:?} of {len}");
        }
        let tail = ConstSlice {
            start: Some(-2),
            stop: None,
            step: 1,
        };
        assert_eq!(tail.position(-1, Some(3)), Some(2));
        assert_eq!(tail.position(2, Some(3)), None);
        assert_eq!(tail.position(0, None), None);
    }
}
