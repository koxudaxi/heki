//! Value types of the Advisory lane's receiver typing: classes with the arguments of known
//! generic containers (`list[Model]`, `dict[str, Model]`, `tuple[Model, int]`,
//! `Iterator[Model]`), so that the items a value yields when it is iterated, subscripted, or
//! unpacked have a class too. Types are hints for finding call targets and the classes of
//! accessed attributes; they never reach the Soundness lane.

use std::collections::BTreeSet;
use std::sync::Arc;

use heki_ir::walk::Join;
use heki_ir::{BinOpKind, BuiltinKind, InstKind, VarId};
use heki_kb::{ArgFact, LiteralValue};
use serde::{Deserialize, Serialize};

/// Deepest nesting of tracked type arguments (`dict[str, list[Model]]` nests 2 deep); deeper
/// arguments are dropped, so loops that build nested containers stay finite.
pub(crate) const MAX_DEPTH: usize = 4;

/// Most classes a union joined from stores or paths keeps (`Model | Field | Node`): a join
/// needing more classes than this and than either of its inputs has no tracked type, so a loop
/// storing another class each round stays finite.
pub(crate) const MAX_UNION: usize = 3;

/// Most classes a union an annotation declares keeps (`A | B | C | D`, also through a type
/// alias): the annotation's text bounds it, and a call on it follows as many targets as a call
/// through a class hierarchy (`resolver::CHA_CANDIDATE_LIMIT`). A declaration of more classes
/// has no tracked type.
pub(crate) const MAX_DECLARED_UNION: usize = crate::resolver::CHA_CANDIDATE_LIMIT;

/// Most named objects a [`Ty::OneOf`] keeps: as many as a table of functions holds
/// (`ModuleDecls::tables`), an item of which is one of its values. A value of more has no
/// tracked type, so a chain of merges each adding an object stops growing its values there
/// instead of keeping every object before it at every link.
pub(crate) const MAX_NAMED: usize = 256;

/// Why what heki finds is one candidate only, the stronger reason last: of two reasons it counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Opening {
    /// A declaration or a class statement reads the last names of the class, this many, as
    /// attributes (`pkg.model.Backend`: 2), where `from pkg.model import Backend` reads none. It
    /// opens no value: [`Self::Candidate`] where a package may hold another object for the
    /// submodule read on the way, else nothing (`resolver::ProjectDecls::opened_read`), as
    /// `resolver::ProjectDecls::declared_ty` says for every type declared.
    Attributes(u8),
    /// An attribute was read of an instance that may hold no value of its own, where a class body
    /// binds the name to a value of another class (`resolver::ProjectDecls::past_class_values`).
    /// It opens no value: only the targets of a call through it or through what is read from it
    /// ask for it ([`Ty::candidate`]), and any other question reads what the stores bind.
    /// Without `in_production`, only an instance of a class a test module defines may find the
    /// value, which only the code of test modules holds.
    ClassValue { in_production: bool },
    /// Only a name this project's own statements may bind to another object stands before the
    /// class: an annotation names the class through it, or a lookup passes a base a class statement
    /// read through it (`resolver::ProjectDecls::passes_rebound_base`); or the value was read out of
    /// a table handed to code heki does not follow ([`Ty::item_handed_on`]); or an argument of the
    /// call names the class (`session.get(Order, 1)`, `infer::passed`). Whether a call or a read
    /// finds every target asks for it; the contracts tie the value to the class
    /// (`resolver::Val::tied`), and any other question reads the classes heki knows.
    Candidate,
    /// A lookup finds a binding a class body read, or passes a base a class statement read,
    /// through an import name that may hold another object
    /// (`resolver::ProjectDecls::body_read_through_rebound_import`,
    /// `resolver::ProjectDecls::read_through_rebound_import`).
    Import,
    /// The name may be bound otherwise, or a call may run another object than its definitions.
    Other,
}

/// What the Advisory lane knows about a value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Ty {
    /// A named object: a module, class, function, or external symbol (by fqn).
    Ref(String),
    /// A class object that is the class `fqn` or one of its subclasses (`cls` in a class
    /// method): what it constructs and calls dispatches along the class hierarchy.
    Class(String),
    /// `super()` inside a method of the class `fqn`.
    Super(String),
    /// An instance of one class.
    Inst(Obj),
    /// `typing.Self` in a declaration: the type of the receiver.
    SelfType,
    /// A `functools.partial(f, ...)` object: calling it calls `f`, after the arguments it holds.
    Partial(Box<Ty>, Held, HeldKeywords),
    /// An `operator.attrgetter` or `operator.itemgetter` object made with constant arguments:
    /// calling it reads what it names of the value it is called with.
    Getter(Getter),
    /// The coroutine a call of an `async def` returns: awaiting it gives the inner type, what
    /// the function's declaration says it returns.
    Coroutine(Box<Ty>),
    /// An instance of one of two to [`MAX_DECLARED_UNION`] classes (sorted by class, one entry
    /// per class): more than [`MAX_UNION`] only as an annotation declares them.
    Union(Vec<Obj>),
    /// One of two to [`MAX_NAMED`] named objects, by fqn (sorted): what several paths bind, or
    /// an item of a table of functions (`HANDLERS[kind]`). Calling it calls one of them.
    OneOf(Arc<[String]>),
    /// A named object, class object or `super()` object a call that may run another object
    /// than its definitions gave ([`Ty::opened`]): what calls through it resolve to is what they
    /// resolve to through the type it holds, one candidate of what they may run, for the reason.
    Open(Box<(Ty, Opening)>),
}

/// What an `operator.attrgetter` or `operator.itemgetter` object reads of the value it is
/// called with ([`Ty::Getter`]). Python makes both from their arguments alone, so constant
/// arguments fix what every call of the object reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Getter {
    /// `attrgetter("a", "b.c")`: each name a path of attributes, read one after another (`b`,
    /// then `c` of what `b` gives).
    Attrs(Vec<Vec<String>>),
    /// `itemgetter("a", 0)`: the keys it subscripts the value with.
    Items(Vec<LiteralValue>),
}

impl Getter {
    /// The class of `attrgetter` objects.
    pub(crate) const ATTRS: &'static str = "operator.attrgetter";
    /// The class of `itemgetter` objects.
    pub(crate) const ITEMS: &'static str = "operator.itemgetter";

    /// Whether `class` is that of getter objects.
    pub(crate) fn is_class(class: &str) -> bool {
        matches!(class, Self::ATTRS | Self::ITEMS)
    }

    /// The object a call of the getter class `class` ([`Self::is_class`]) makes with `args`, the
    /// constants the call passes (`None` for one that is not), when every argument is one it
    /// takes: a name of one or more dotted parts for `attrgetter`, any constant key for
    /// `itemgetter`. One made of no argument reads nothing: making it raises `TypeError`.
    pub(crate) fn made(
        class: &str,
        args: impl ExactSizeIterator<Item = Option<LiteralValue>>,
    ) -> Option<Getter> {
        // A type can be copied at every use. Keep at most one minimum walk budget of
        // names and keys. Read each argument only while it can still fit: a single
        // long string can be passed many times by name.
        if args.len() == 0 || args.len() > MAX_NAMED {
            return None;
        }
        let mut left = heki_ir::walk::Budget::MIN_STEPS.checked_sub(args.len())?;
        let bounded = args.map(|arg| {
            let value = arg?;
            if let LiteralValue::Str(text) = &value {
                left = left.checked_sub(text.len())?;
            }
            Some(value)
        });
        if class == Self::ITEMS {
            return bounded.collect::<Option<_>>().map(Getter::Items);
        }
        let path = |arg: Option<LiteralValue>| match arg {
            Some(LiteralValue::Str(name)) => {
                let parts: Vec<String> = name.split('.').map(str::to_owned).collect();
                (!parts.iter().any(String::is_empty)).then_some(parts)
            }
            _ => None,
        };
        bounded.map(path).collect::<Option<_>>().map(Getter::Attrs)
    }

    /// The getter class whose `__call__` the library method `symbol` is.
    pub(crate) fn class_called(symbol: &str) -> Option<&'static str> {
        let class = symbol.strip_suffix(".__call__")?;
        [Self::ATTRS, Self::ITEMS].into_iter().find(|c| *c == class)
    }

    /// One step per key or path component plus one per byte of text copied to a read.
    pub(crate) fn steps(&self) -> usize {
        match self {
            Getter::Items(keys) => keys
                .iter()
                .map(|key| match key {
                    LiteralValue::Str(text) => 1 + text.len(),
                    _ => 1,
                })
                .sum(),
            Getter::Attrs(paths) => paths.iter().flatten().map(|name| 1 + name.len()).sum(),
        }
    }

    /// The class of the object.
    pub(crate) fn class(&self) -> &'static str {
        match self {
            Getter::Attrs(_) => Self::ATTRS,
            Getter::Items(_) => Self::ITEMS,
        }
    }
}

/// What a `functools.partial` object passes its callable besides the call's own arguments
/// ([`Ty::Partial`]), ordered from the least to the most a call cannot see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Held {
    /// Nothing: calling the object is calling its callable with the same arguments.
    Nothing,
    /// Keywords only (a `**` mapping among them): the call's positions bind as written, and any
    /// keyword may come from the object.
    Keywords,
    /// Positions, or a `*` unpacking: the call's positions bind past ones heki does not know.
    Positions,
}

impl Held {
    /// What a `functools.partial(f, ...)` call holds for `f`, by the arguments past `f` (`held`,
    /// with `open` when one is unpacked with `*`) and its keywords.
    pub(crate) fn of(held: &[VarId], open: bool, kwargs: &[(Option<String>, VarId)]) -> Self {
        if open || !held.is_empty() {
            Held::Positions
        } else if kwargs.is_empty() {
            Held::Nothing
        } else {
            Held::Keywords
        }
    }
}

/// The keywords a `functools.partial` object passes its callable ([`Ty::Partial`]), with what a
/// call passing each value there knows of it ([`crate::partial::held_fact`]): a call through the
/// object binds them as keywords it passes, unless it writes one itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HeldKeywords {
    /// Each keyword passed on every call, by name (sorted, one entry per name).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<(Box<str>, ArgFact)>,
    /// Other keywords may be passed too: the object unpacks a mapping with `**`, or it is one of
    /// several objects holding different keywords.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

impl HeldKeywords {
    /// No keyword held.
    pub(crate) const NONE: &'static HeldKeywords = &HeldKeywords {
        named: Vec::new(),
        open: false,
    };

    /// The keywords of a call writing `kwargs` (a `**` mapping is a `None` keyword), each
    /// value described by `fact`.
    pub(crate) fn of(
        kwargs: &[(Option<String>, VarId)],
        mut fact: impl FnMut(VarId) -> ArgFact,
    ) -> Self {
        let mut named: Vec<(Box<str>, ArgFact)> = Vec::new();
        let mut open = false;
        for (name, v) in kwargs {
            match name {
                Some(name) => named.push((name.as_str().into(), fact(*v))),
                None => open = true,
            }
        }
        named.sort();
        named.dedup_by(|a, b| a.0 == b.0);
        Self { named, open }
    }

    /// Whether the object passes no keyword.
    pub fn is_empty(&self) -> bool {
        self.named.is_empty() && !self.open
    }

    /// The fact of the value held for `keyword`, when every call passes one.
    pub(crate) fn get(&self, keyword: &str) -> Option<&ArgFact> {
        let i = self
            .named
            .binary_search_by(|(k, _)| (**k).cmp(keyword))
            .ok()?;
        Some(&self.named[i].1)
    }

    /// What a call of one of two objects passes: the keywords both pass, with the value both
    /// hold or an unknown one, and any other where either may pass another.
    pub(crate) fn join(&self, other: &Self) -> Self {
        if self == other {
            return self.clone();
        }
        let same_names = self.named.len() == other.named.len()
            && (self.named.iter().zip(&other.named)).all(|(a, b)| a.0 == b.0);
        let named = self.named.iter().filter_map(|(k, fact)| {
            let theirs = other.get(k)?;
            let fact = if fact == theirs {
                fact.clone()
            } else {
                ArgFact::default()
            };
            Some((k.clone(), fact))
        });
        Self {
            named: named.collect(),
            open: self.open || other.open || !same_names,
        }
    }

    /// What a partial object holding these keywords passes when its callable is another object
    /// passing `inner`: a keyword of this one replaces the inner one's, and a mapping it unpacks
    /// may replace any of them.
    pub(crate) fn over(&self, inner: &Self) -> Self {
        if inner.is_empty() {
            return self.clone();
        }
        if self.open {
            return Self {
                named: self.named.clone(),
                open: true,
            };
        }
        let mut named: Vec<(Box<str>, ArgFact)> = (inner.named.iter())
            .filter(|(k, _)| self.get(k).is_none())
            .chain(self.named.iter())
            .cloned()
            .collect();
        named.sort();
        Self {
            named,
            open: inner.open,
        }
    }

    /// Whether every value held is a constant a call could pass: a literal or a value of an
    /// exact class, or flags the catalog decides (`decides_flag`). Such a value is never a
    /// callable a library call runs.
    pub(crate) fn all_constant(&self, decides_flag: impl Fn(&str) -> bool) -> bool {
        !self.open
            && self.named.iter().all(|(_, f)| {
                f.literal.is_some()
                    || f.exact
                    || (!f.flags.is_empty() && f.flags.iter().all(|x| decides_flag(x)))
            })
    }
}

/// An instance of a class, with the type arguments of a known generic container.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Obj {
    pub class: String,
    pub args: Args,
    /// A declaration the Python environment holds gave the instance its class, directly or
    /// through the value it was read from (`heki_kb::TypeOrigin::Configured`). Nothing pins
    /// that declaration, so a call on the instance may run other code where the environment
    /// holds another version of the package.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlocked: bool,
    /// A call whose targets code may bind again past the class bodies (`Tools.resolve = other`)
    /// gave the instance its class, directly or through the value it was read from. The
    /// declared result is one candidate only, so a call on the instance may run other code.
    /// So is a class an annotation names through a name that may hold another object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Opening>,
    /// Project subclasses of the class the instance is known not to be an instance of.
    #[serde(default, skip_serializing_if = "Excluded::is_empty")]
    pub excluded: Excluded,
}

/// Most classes an [`Excluded`] keeps: as many as a call follows through a class hierarchy
/// (`resolver::CHA_CANDIDATE_LIMIT`). A test ruling out more keeps the ones it has, so a call
/// on the value follows the overrides of the rest.
pub(crate) const MAX_EXCLUDED: usize = crate::resolver::CHA_CANDIDATE_LIMIT;

/// The project subclasses of an instance's class that a failed `isinstance` test ruled out
/// (sorted, one entry per class): a call on the instance runs no override they or their
/// subclasses define. One pointer wide, since nearly every instance excludes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Excluded(Option<Arc<Box<[String]>>>);

impl Excluded {
    /// Excludes no class.
    pub(crate) const EMPTY: Excluded = Excluded(None);
    pub(crate) const NONE: &'static Excluded = &Excluded::EMPTY;

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The classes ruled out.
    pub(crate) fn ruled_out(&self) -> &[String] {
        self.0.as_deref().map_or(&[], |classes| classes)
    }

    /// These classes and `more`, up to [`MAX_EXCLUDED`].
    pub(crate) fn adding(&self, more: impl IntoIterator<Item = String>) -> Excluded {
        let mut classes: Vec<String> = self.ruled_out().to_vec();
        for class in more {
            if classes.len() < MAX_EXCLUDED && !classes.contains(&class) {
                classes.push(class);
            }
        }
        Excluded::from_classes(classes)
    }

    /// The classes both rule out: what a value of either is known not to be.
    pub(crate) fn shared_with(&self, other: &Excluded) -> Excluded {
        if self == other {
            return self.clone();
        }
        let both = (self.ruled_out().iter()).filter(|c| other.ruled_out().contains(c));
        Excluded::from_classes(both.cloned().collect())
    }

    fn from_classes(mut classes: Vec<String>) -> Excluded {
        classes.sort();
        classes.dedup();
        Excluded((!classes.is_empty()).then(|| Arc::new(classes.into_boxed_slice())))
    }
}

/// The tracked type arguments of an instance.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Args {
    /// None tracked.
    #[default]
    None,
    /// The items iterating the value yields (a sequence, set, iterator, generator, view, or
    /// `tuple[T, ...]`): also what an integer subscript of a sequence returns.
    Items(Box<Elem>),
    /// A mapping: iterating it yields keys, a subscript returns a value.
    Map(Box<Elem>, Box<Elem>),
    /// A tuple of known length, by position.
    Tuple(Vec<Elem>),
    /// The value the object holds: what awaiting a future (`FUTURE_CLASSES`) gives, and what
    /// the methods the catalog says return it give (`returns_held`: a future's `result()`, a
    /// context variable's `get()`).
    Result(Box<Elem>),
    /// What an instance of a class whose constructor `@dataclass(frozen=True)` or
    /// `typing.NamedTuple` generates holds in its fields, by name, for the fields that hold a
    /// named object (a function, a class) or `None` (`Elem::Empty`): what the call constructing
    /// it bound them to (`resolver::fields`). A field not listed holds a value of its declared
    /// type.
    Fields(Box<[(Box<str>, Elem)]>),
    /// What calling the value gives (`Callable[..., T]`): an instance of one class or one class
    /// object ([`Args::returns`]).
    Returns(Box<Ty>),
    /// The type arguments an annotation gives an instance of a project class with type
    /// parameters (`Site[Schema]`), by position: what its attributes annotated with a parameter
    /// hold (`crate::resolver::ClassDecl::param_attrs`); or the arguments of a library class
    /// that is no generic container (`re.Match[str]`), for the `~N` of its stub rows
    /// (`crate::stub_types`). An argument that may be `None` is unknown.
    TypeArgs(Vec<Elem>),
}

/// The type of the items in one slot of a container.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Elem {
    /// No item can be there (an empty display).
    Empty,
    Of(Ty),
    Unknown,
}

/// What the type arguments of a generic class mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Generic {
    /// `C[T]`: iterating yields `T`.
    Items,
    /// `C[K, V]`: a mapping.
    Map,
    /// `ItemsView[K, V]`: iterating yields `tuple[K, V]`.
    Pairs,
    /// `Counter[K]`: a mapping from `K` to `int`.
    Counter,
    /// `tuple[A, B]` / `tuple[T, ...]`.
    Tuple,
    /// `C[T]`: the object holds one value of `T` ([`Args::Result`]).
    Held,
    /// `Callable[[A, B], T]` / `Callable[..., T]`: calling the value gives `T`
    /// ([`Args::Returns`]).
    Returns,
}

/// Generic containers and holders by the fqn an annotation resolves to (`typing.List` and the
/// other aliases of builtins resolve to the builtin). Annotations are read without the catalog,
/// so the meaning of a class's arguments is kept here; what its methods return of them is the
/// catalog's (`returns_held`).
const GENERICS: &[(&str, Generic)] = &[
    ("builtins.list", Generic::Items),
    ("builtins.set", Generic::Items),
    ("builtins.frozenset", Generic::Items),
    ("builtins.dict", Generic::Map),
    ("builtins.frozendict", Generic::Map),
    ("builtins.tuple", Generic::Tuple),
    ("collections.deque", Generic::Items),
    ("collections.defaultdict", Generic::Map),
    ("collections.OrderedDict", Generic::Map),
    ("collections.ChainMap", Generic::Map),
    ("collections.Counter", Generic::Counter),
    ("typing.Sequence", Generic::Items),
    ("typing.MutableSequence", Generic::Items),
    ("typing.Iterable", Generic::Items),
    ("typing.Iterator", Generic::Items),
    ("typing.Collection", Generic::Items),
    ("typing.Reversible", Generic::Items),
    ("typing.AbstractSet", Generic::Items),
    ("typing.MutableSet", Generic::Items),
    ("typing.KeysView", Generic::Items),
    ("typing.ValuesView", Generic::Items),
    ("typing.ItemsView", Generic::Pairs),
    ("typing.AsyncIterable", Generic::Items),
    ("typing.AsyncIterator", Generic::Items),
    ("typing.Generator", Generic::Items),
    ("typing.AsyncGenerator", Generic::Items),
    ("typing.Deque", Generic::Items),
    ("typing.Mapping", Generic::Map),
    ("typing.MutableMapping", Generic::Map),
    ("typing.ChainMap", Generic::Map),
    ("typing.Counter", Generic::Counter),
    ("collections.abc.Sequence", Generic::Items),
    ("collections.abc.MutableSequence", Generic::Items),
    ("collections.abc.Iterable", Generic::Items),
    ("collections.abc.Iterator", Generic::Items),
    ("collections.abc.Collection", Generic::Items),
    ("collections.abc.Reversible", Generic::Items),
    ("collections.abc.Set", Generic::Items),
    ("collections.abc.MutableSet", Generic::Items),
    ("collections.abc.KeysView", Generic::Items),
    ("collections.abc.ValuesView", Generic::Items),
    ("collections.abc.ItemsView", Generic::Pairs),
    ("collections.abc.AsyncIterable", Generic::Items),
    ("collections.abc.AsyncIterator", Generic::Items),
    ("collections.abc.Generator", Generic::Items),
    ("collections.abc.AsyncGenerator", Generic::Items),
    ("collections.abc.Mapping", Generic::Map),
    ("collections.abc.MutableMapping", Generic::Map),
    ("contextvars.ContextVar", Generic::Held),
    ("typing.Callable", Generic::Returns),
    ("collections.abc.Callable", Generic::Returns),
];

/// The generic container or holder `class` is, if any: a future (`heki_kb::FUTURE_CLASSES`)
/// holds the result its argument names (`Future[Model]`).
pub(crate) fn generic(class: &str) -> Option<Generic> {
    GENERICS
        .iter()
        .find(|(c, _)| *c == class)
        .map(|(_, g)| *g)
        .or_else(|| {
            heki_kb::FUTURE_CLASSES
                .contains(&class)
                .then_some(Generic::Held)
        })
}

/// The tracked arguments of an instance of a generic class of kind `kind` written with the type
/// arguments `args` (an annotation's, or a stub row's): `elem` types one argument, `returns`
/// gives the arguments of a `Callable` from its result argument.
pub(crate) fn generic_args(
    kind: Generic,
    args: &[&str],
    elem: impl Fn(&str) -> Elem,
    returns: impl Fn(&str) -> Args,
) -> Args {
    let at = |i: usize| args.get(i).map_or(Elem::Unknown, |a| elem(a));
    match kind {
        Generic::Items => Args::items(at(0)),
        Generic::Map => Args::map(at(0), at(1)),
        Generic::Pairs => Args::items(Elem::Of(Ty::container(
            "builtins.tuple",
            Args::Tuple(vec![at(0), at(1)]),
        ))),
        Generic::Counter => Args::map(at(0), Elem::Of(Ty::inst("builtins.int"))),
        // `tuple[()]` is the empty tuple, `tuple[T, ...]` a tuple of any length.
        Generic::Tuple => match args {
            ["()"] => Args::Tuple(Vec::new()),
            [_, "..."] => Args::items(at(0)),
            _ => Args::Tuple((0..args.len()).map(at).collect()),
        },
        Generic::Held => Args::result(at(0)),
        // `Callable[[A, B], T]`, `Callable[..., T]`.
        Generic::Returns => match args {
            [_, result] => returns(result),
            _ => Args::None,
        },
    }
}

/// Whether `class` is a generic container class of the runtime, the builtin and `collections`
/// classes of [`GENERICS`]: subscripting the class object with types gives an alias of it
/// (`types.GenericAlias`: `frozenset[str]`), which constructs the class when called and reads
/// the class's attributes. The `typing` names are aliases that need not construct anything
/// (`typing.List[int]()` raises), and the `collections.abc` classes are abstract.
pub(crate) fn runtime_generic(class: &str) -> bool {
    generic(class).is_some()
        && matches!(
            class.rsplit_once('.'),
            Some(("builtins" | "collections", _))
        )
}

/// Augmented assignments changing a container in place, by the container's class: `xs += ys`
/// extends a list, `s |= t` updates a set (`__iadd__`, `__ior__`, ...).
const IN_PLACE_OPERATORS: &[(&str, &[BinOpKind])] = &[
    ("builtins.list", &[BinOpKind::Add, BinOpKind::Mult]),
    ("builtins.bytearray", &[BinOpKind::Add, BinOpKind::Mult]),
    (
        "builtins.set",
        &[
            BinOpKind::BitOr,
            BinOpKind::BitAnd,
            BinOpKind::Sub,
            BinOpKind::BitXor,
        ],
    ),
    ("builtins.dict", &[BinOpKind::BitOr]),
    ("collections.deque", &[BinOpKind::Add, BinOpKind::Mult]),
    ("collections.OrderedDict", &[BinOpKind::BitOr]),
    ("collections.defaultdict", &[BinOpKind::BitOr]),
    (
        "collections.Counter",
        &[
            BinOpKind::Add,
            BinOpKind::Sub,
            BinOpKind::BitOr,
            BinOpKind::BitAnd,
        ],
    ),
];

/// Whether `x op= y` changes the container `x`, an instance of `class`, in place, and so gives
/// the container itself.
pub(crate) fn changes_in_place(class: &str, op: BinOpKind) -> bool {
    IN_PLACE_OPERATORS
        .iter()
        .any(|(c, ops)| *c == class && ops.contains(&op))
}

/// The `typing` generic an unresolved annotation name means (`Iterable` in a string
/// annotation that never imports it), as `typing.<name>`.
pub(crate) fn typing_generic(name: &str) -> Option<String> {
    let fqn = format!("typing.{name}");
    generic(&fqn).map(|_| fqn)
}

impl Ty {
    /// An instance of `class` without tracked arguments.
    pub fn inst(class: impl Into<String>) -> Self {
        Ty::Inst(Obj {
            class: class.into(),
            args: Args::None,
            unlocked: false,
            open: None,
            excluded: Excluded::default(),
        })
    }

    /// An instance of `class` with `args`, which are dropped when they nest too deep.
    pub(crate) fn container(class: &str, args: Args) -> Self {
        Ty::Inst(Obj {
            class: class.to_owned(),
            args: args.within_depth(),
            unlocked: false,
            open: None,
            excluded: Excluded::default(),
        })
    }

    /// The instance a value is (`None` for named objects, `super()`, partial and getter
    /// objects, and unions).
    pub fn obj(&self) -> Option<&Obj> {
        match self {
            Ty::Inst(o) => Some(o),
            Ty::Ref(_)
            | Ty::Class(_)
            | Ty::Super(_)
            | Ty::SelfType
            | Ty::Partial(..)
            | Ty::Getter(_)
            | Ty::Coroutine(_)
            | Ty::Union(_)
            | Ty::OneOf(_)
            | Ty::Open(_) => None,
        }
    }

    /// What calling the value gives when it is a `Callable[..., T]` of one class `T`
    /// ([`Args::Returns`]).
    pub(crate) fn returned(&self) -> Option<&Ty> {
        match &self.obj()?.args {
            Args::Returns(result) => Some(result),
            _ => None,
        }
    }

    /// The instances a value may be: one for an instance, those of a union.
    pub(crate) fn members(&self) -> &[Obj] {
        match self {
            Ty::Inst(o) => std::slice::from_ref(o),
            Ty::Union(os) => os,
            Ty::Ref(_)
            | Ty::Class(_)
            | Ty::Super(_)
            | Ty::SelfType
            | Ty::Partial(..)
            | Ty::Getter(_)
            | Ty::Coroutine(_)
            | Ty::OneOf(_)
            | Ty::Open(_) => &[],
        }
    }

    /// The type with every instance in it marked [`Obj::unlocked`], also those of its type
    /// arguments: what a declaration the Python environment holds gives, and what is read from
    /// a value of such a type. Declarations give no partial object or coroutine.
    pub(crate) fn unlocked(&self) -> Ty {
        self.map_members(|o| {
            Some(Obj {
                class: o.class.clone(),
                args: o.args.map_elems(|t| Some(t.unlocked())),
                unlocked: true,
                open: o.open,
                excluded: o.excluded.clone(),
            })
        })
        .unwrap_or_else(|| self.clone())
    }

    /// Whether a call on the value resolves through a declaration nothing pins: an instance it
    /// may be is [`Obj::unlocked`].
    pub(crate) fn is_unlocked(&self) -> bool {
        self.members().iter().any(|o| o.unlocked)
    }

    /// The type marked open: what a call that may run another object than its definitions
    /// gives, and what is read from a value of such a type. It keeps what calls through it
    /// resolve to and carries the mark where those calls look: awaiting a coroutine reaches the
    /// value it holds, which carries it as [`Self::open_value`] says.
    pub(crate) fn opened(&self) -> Ty {
        self.clone().opened_as(Some(Opening::Other))
    }

    /// [`Self::opened`] for the reason `why`; the type as it is where nothing opens it. What is
    /// read from an open value is open for the value's reason ([`Self::opening`]).
    pub(crate) fn opened_as(self, why: Option<Opening>) -> Ty {
        match (why, &self) {
            (None, _) => self,
            (Some(why), Ty::Coroutine(t)) => Ty::Coroutine(Box::new(t.open_value(why))),
            (Some(why), _) => self.open_value(why),
        }
    }

    /// The value marked open: an instance on its [`Obj::open`] (its type arguments too), a
    /// value of any other shape in a [`Ty::Open`].
    fn open_value(&self, why: Opening) -> Ty {
        match self {
            // An open value is opened once: its own value is wrapped again.
            _ if self.members().is_empty() => {
                let why = self.marked().map_or(why, |was| was.max(why));
                Ty::Open(Box::new((self.through_open().clone(), why)))
            }
            _ => self
                .map_members(|o| {
                    Some(Obj {
                        args: match why {
                            // How the head is read says nothing of its arguments.
                            Opening::Attributes(_) => o.args.clone(),
                            _ => o.args.map_elems(|t| Some(t.open_value(why))),
                        },
                        open: o.open.max(Some(why)),
                        ..o.clone()
                    })
                })
                .unwrap_or_else(|| self.clone()),
        }
    }

    /// Whether the value may be a builtin container that code can change ([`Container`]), or
    /// hold one in what no code changes: a tuple keeps its list, and the list takes other items.
    pub(crate) fn holds_container(&self) -> bool {
        let has_one = |e: &Elem| e.known().is_some_and(Ty::holds_container);
        (self.members().iter()).any(|o| {
            Container::of_class(&o.class).is_some()
                || match &o.args {
                    Args::Items(item) => has_one(item),
                    Args::Map(key, value) => has_one(key) || has_one(value),
                    Args::Tuple(items) => items.iter().any(has_one),
                    _ => false,
                }
        })
    }

    /// The container's type once code heki does not follow may have put other items into it:
    /// [`Self::item_handed_on`] for each, with the container's annotation `declared`. A tuple
    /// keeps its items: they are of this type in turn.
    pub(crate) fn container_handed_on(&self, declared: Option<&Ty>) -> Ty {
        self.map_items(declared, |changeable, t, said| match changeable {
            true => t.item_handed_on(said),
            false => t.container_handed_on(said),
        })
    }

    /// [`Self::container_handed_on`] for the containers inside it, at any depth.
    pub(crate) fn inner_handed_on(&self, declared: Option<&Ty>) -> Ty {
        self.map_items(declared, |_, t, said| {
            t.container_handed_on(said).inner_handed_on(said)
        })
    }

    /// What reading a place of this type gives, where `handed_on` says whether the project hands
    /// its container on, or for [`heki_ir::INNER`] (repeated: that deep) one inside it.
    pub(crate) fn read_from_place(
        self,
        declared: Option<&Ty>,
        handed_on: impl Fn(&str) -> bool,
    ) -> Ty {
        if !self.holds_container() {
            return self;
        }
        let t = self.map_items(declared, |_, t, said| t.read_inside(said, &handed_on));
        match handed_on("") {
            true => t.container_handed_on(declared),
            false => t,
        }
    }

    /// [`Self::read_from_place`] for what the container of the place holds.
    pub(crate) fn read_inside(&self, declared: Option<&Ty>, on: &dyn Fn(&str) -> bool) -> Ty {
        if !self.holds_container() || on(heki_ir::INNER) {
            return self.container_handed_on(declared).inner_handed_on(declared);
        }
        self.map_items(declared, |_, t, said| {
            t.read_inside(said, &|part| on(&(part.to_owned() + heki_ir::INNER)))
        })
    }

    /// The type of the items of a container, or of the values of a mapping.
    pub(crate) fn held_item(&self) -> Option<&Ty> {
        self.held(false)
    }

    /// [`Self::held_item`], or for `key` what iterating the container gives: a mapping's keys.
    fn held(&self, key: bool) -> Option<&Ty> {
        match &self.obj()?.args {
            Args::Items(e) | Args::Map(e, _) if key => e.known(),
            Args::Items(e) | Args::Map(_, e) => e.known(),
            _ => None,
        }
    }

    /// [`Self::held_item`], or of a tuple of known length the type of the item at `at`.
    fn held_at(&self, at: usize) -> Option<&Ty> {
        match &self.obj()?.args {
            Args::Tuple(items) => items.get(at)?.known(),
            _ => self.held_item(),
        }
    }

    /// What an item of a container gives: what the container's annotation says of the item
    /// (`said`), when the stored value says no more (`type[Job]` for the class `Job`: the one
    /// added may be a subclass), else one candidate.
    pub(crate) fn item_handed_on(&self, said_of_it: Option<&Ty>) -> Ty {
        let said = match self {
            Ty::Ref(class) => Ty::Class(class.clone()),
            _ => self.clone(),
        };
        match said_of_it == Some(&said) {
            true => said,
            false => self.open_value(Opening::Candidate),
        }
    }

    /// The type with `f` of the items of the objects it may be, each given whether code can put
    /// another item in its place ([`Container`]) and what `declared`, their annotation, says of
    /// it: of a mapping's keys what iterating it gives ([`Self::held`]), of any other item
    /// [`Self::held_at`].
    pub(crate) fn map_items(
        &self,
        declared: Option<&Ty>,
        f: impl Fn(bool, &Ty, Option<&Ty>) -> Ty,
    ) -> Ty {
        self.map_members(|o| {
            let changeable = Container::of_class(&o.class).is_some();
            let item = |t: &Ty, said: Option<&Ty>| Some(f(changeable, t, said));
            let said = |key: bool| declared.and_then(|d| d.held(key));
            let args = match &o.args {
                Args::Tuple(items) => {
                    let said = |at: usize| declared.and_then(|d| d.held_at(at));
                    let items = items.iter().enumerate();
                    Args::Tuple(items.map(|(at, e)| e.map(|t| item(t, said(at)))).collect())
                }
                Args::Items(_) | Args::Map(..) => {
                    (o.args).map_keyed(|t| item(t, said(true)), |t| item(t, said(false)))
                }
                _ => return Some(o.clone()),
            };
            Some(Obj { args, ..o.clone() })
        })
        .unwrap_or_else(|| self.clone())
    }

    /// Whether a call through the value resolves through a result its call may not give
    /// ([`Self::opened`]).
    /// A coroutine or partial object is open when what it holds is, through every wrapper.
    pub(crate) fn is_open(&self) -> bool {
        self.opening().is_some()
    }

    /// Why the value is open ([`Self::is_open`]).
    pub(crate) fn opening(&self) -> Option<Opening> {
        self.candidate()
            .filter(|why| !matches!(why, Opening::ClassValue { .. }))
    }

    /// Why a call through the value may run another object than its type tells: the reason it is
    /// open for, or [`Opening::ClassValue`].
    pub(crate) fn candidate(&self) -> Option<Opening> {
        (self.marked()).filter(|why| !matches!(why, Opening::Attributes(_)))
    }

    /// [`Self::opening`], also of a declared type that opens nothing ([`Opening::Attributes`]).
    pub(crate) fn marked(&self) -> Option<Opening> {
        match self {
            Ty::Open(t) => Some(t.1),
            Ty::Coroutine(t) | Ty::Partial(t, ..) => t.marked(),
            _ => self.members().iter().filter_map(|o| o.open).max(),
        }
    }

    /// The type calls through the value resolve on: the one a [`Ty::Open`] holds, any other as
    /// it is.
    pub(crate) fn through_open(&self) -> &Ty {
        match self {
            Ty::Open(t) => &t.0,
            _ => self,
        }
    }

    /// The type without a mark that opens nothing ([`Opening::Attributes`]) around it: what a
    /// reader matching a class object takes.
    pub(crate) fn unmarked(&self) -> &Ty {
        match self.is_open() {
            true => self,
            false => self.through_open(),
        }
    }

    /// The type of a value that is one of `objs` (joined by class) as stores or paths collect
    /// them: an instance, a union of at most [`MAX_UNION`] classes, or `None` for none or more.
    pub(crate) fn of_members(objs: impl IntoIterator<Item = Obj>) -> Option<Ty> {
        Ty::of_members_up_to(objs, MAX_UNION)
    }

    /// The type of a value that is one of `objs` as an annotation declares them: a union of at
    /// most [`MAX_DECLARED_UNION`] classes.
    pub(crate) fn of_declared(objs: impl IntoIterator<Item = Obj>) -> Option<Ty> {
        Ty::of_members_up_to(objs, MAX_DECLARED_UNION)
    }

    /// The type of a value that is one of `objs`, some of the members `whole` of one union (what
    /// an `isinstance` test keeps of it, or its members mapped): a part of a declared union is
    /// bounded by it, as large as it may be.
    pub(crate) fn of_part(objs: impl IntoIterator<Item = Obj>, whole: &[Obj]) -> Option<Ty> {
        Ty::of_members_up_to(objs, Ty::part_limit(whole))
    }

    /// The most classes [`Self::of_part`] holds of a part of the union `whole`.
    pub(crate) fn part_limit(whole: &[Obj]) -> usize {
        MAX_UNION.max(whole.len())
    }

    /// The type of a value that is one of `objs` (joined by class): an instance, a union of at
    /// most `most` classes, or `None` for none or more.
    fn of_members_up_to(objs: impl IntoIterator<Item = Obj>, most: usize) -> Option<Ty> {
        let mut out: Vec<Obj> = Vec::new();
        for o in objs {
            match out.binary_search_by(|x| x.class.cmp(&o.class)) {
                Ok(i) => {
                    out[i].args = out[i].args.join(&o.args);
                    out[i].unlocked |= o.unlocked;
                    out[i].open = out[i].open.max(o.open);
                    out[i].excluded = out[i].excluded.shared_with(&o.excluded);
                }
                Err(i) => out.insert(i, o),
            }
        }
        match out.len() {
            1 => out.pop().map(Ty::Inst),
            n if (2..=most).contains(&n) => Some(Ty::Union(out)),
            _ => None,
        }
    }

    /// Maps every instance the value may be (a union member by member).
    pub(crate) fn map_members(&self, f: impl Fn(&Obj) -> Option<Obj>) -> Option<Ty> {
        match self {
            Ty::Inst(o) => f(o).map(Ty::Inst),
            Ty::Union(os) => Ty::of_part(os.iter().map(f).collect::<Option<Vec<_>>>()?, os),
            Ty::Ref(_)
            | Ty::Class(_)
            | Ty::Super(_)
            | Ty::SelfType
            | Ty::Partial(..)
            | Ty::Getter(_)
            | Ty::Coroutine(_)
            | Ty::OneOf(_)
            | Ty::Open(_) => Some(self.clone()),
        }
    }

    /// The type under the names `renamed` gives, `None` when it gives none of its names one.
    pub(crate) fn renamed(&self, renamed: &dyn Fn(&str) -> Option<String>) -> Option<Ty> {
        let new = |name: &String| renamed(name).unwrap_or_else(|| name.clone());
        let out = match self {
            Ty::Ref(name) => Ty::Ref(new(name)),
            Ty::Class(name) => Ty::Class(new(name)),
            Ty::Open(t) => t.0.renamed(renamed)?.opened_as(Some(t.1)),
            Ty::OneOf(names) => {
                let names: BTreeSet<String> = names.iter().map(new).collect();
                Ty::OneOf(names.into_iter().collect())
            }
            _ => self.map_members(|o| {
                let class = new(&o.class);
                Some(Obj { class, ..o.clone() })
            })?,
        };
        (out != *self).then_some(out)
    }

    /// The type of another instance of the same classes: the fields of every instance hold
    /// values of their declared types. `typing.Self` of a method's result, a copy given other
    /// values, and a class object's call (`cls(...)`, which may construct a subclass) make one.
    pub(crate) fn without_fields(&self) -> Ty {
        self.map_members(|o| {
            Some(Obj {
                class: o.class.clone(),
                args: match &o.args {
                    Args::Fields(_) => Args::None,
                    other => other.clone(),
                },
                unlocked: o.unlocked,
                open: o.open,
                excluded: Excluded::default(),
            })
        })
        .unwrap_or_else(|| self.clone())
    }

    /// Whether the type is a list, deque, set, or dict that says nothing of its items (`list`
    /// as annotated, not `list[Handler]`).
    pub(crate) fn is_bare_container(&self) -> bool {
        matches!(self, Ty::Inst(o) if o.args == Args::None && Container::of_class(&o.class).is_some())
    }

    /// What an attribute annotated with the bare container class `self` (`list`) holds when its
    /// stores give `stored`: that type when it is an instance of the class (`list[Handler]`),
    /// the annotation otherwise.
    pub(crate) fn holding_stored(&self, stored: Option<Ty>) -> Ty {
        match (stored, self) {
            (Some(Ty::Inst(t)), Ty::Inst(declared)) if t.class == declared.class => Ty::Inst(t),
            _ => self.clone(),
        }
    }

    /// The type with the items of every instance unknown: what a container holds once code
    /// heki does not follow item by item adds to it.
    pub(crate) fn without_items(&self) -> Ty {
        self.map_members(|o| {
            Some(Obj {
                class: o.class.clone(),
                args: Args::None,
                unlocked: o.unlocked,
                open: o.open,
                excluded: o.excluded.clone(),
            })
        })
        .unwrap_or_else(|| self.clone())
    }

    /// The type once changes in place have added `added` to the value: each list, deque, set,
    /// or dict joins the items, or the keys and values, of its kind; any other instance keeps no
    /// items, and the fields it holds ([`Args::Fields`], which no change in place stores).
    pub(crate) fn with_added(&self, added: &Added) -> Ty {
        self.map_members(|o| {
            let args = match (Container::of_class(&o.class), &o.args) {
                (Some(Container::Sequence), Args::Items(e)) => Args::items(e.join(&added.sequence)),
                (Some(Container::Set), Args::Items(e)) => Args::items(e.join(&added.set)),
                (Some(Container::Map), Args::Map(k, v)) => {
                    Args::map(k.join(&added.keys), v.join(&added.values))
                }
                (_, Args::Fields(fields)) => Args::Fields(fields.clone()),
                _ => Args::None,
            };
            Some(Obj {
                class: o.class.clone(),
                args: args.within_depth(),
                unlocked: o.unlocked,
                open: o.open,
                excluded: o.excluded.clone(),
            })
        })
        .unwrap_or_else(|| self.clone())
    }

    /// The declared type with `Self` bound to the receiver type `recv`, or `None` when it
    /// mentions `Self` without a receiver; an item mentioning it is then unknown.
    pub(crate) fn bind_self(&self, recv: Option<&Ty>) -> Option<Ty> {
        match self {
            Ty::SelfType => recv.map(Ty::without_fields),
            _ => self.map_members(|o| {
                Some(Obj {
                    class: o.class.clone(),
                    args: o.args.map_elems(|t| t.bind_self(recv)),
                    unlocked: o.unlocked,
                    open: o.open,
                    excluded: Excluded::default(),
                })
            }),
        }
    }

    /// The least type covering both: the instances of both (one class with joined arguments,
    /// or a union of a few), or `None` when no tracked type does. A read of a class's name and
    /// a class object of it have none here: the name may hold another object
    /// (`resolver::TypeCtx::join` knows when it does not).
    pub fn join(&self, other: &Ty) -> Option<Ty> {
        if self == other {
            return Some(self.clone());
        }
        match (self, other) {
            (Ty::Inst(a), Ty::Inst(b)) if a.class == b.class => Some(Ty::Inst(Obj {
                class: a.class.clone(),
                args: a.args.join(&b.args),
                unlocked: a.unlocked || b.unlocked,
                open: a.open.max(b.open),
                excluded: a.excluded.shared_with(&b.excluded),
            })),
            (Ty::Ref(_) | Ty::OneOf(_), Ty::Ref(_) | Ty::OneOf(_)) => {
                Ty::one_of(self.named().iter().chain(other.named()).cloned())
            }
            // A call of either calls one of their callables; a named object is a partial object
            // holding nothing (`{"a": f, "b": partial(g)}`).
            (Ty::Partial(a, held_a, keywords_a), Ty::Partial(b, held_b, keywords_b)) => {
                Ty::partial_of_either(a, b, (*held_a).max(*held_b), keywords_a.join(keywords_b))
            }
            (Ty::Partial(a, held, keywords), named @ (Ty::Ref(_) | Ty::OneOf(_)))
            | (named @ (Ty::Ref(_) | Ty::OneOf(_)), Ty::Partial(a, held, keywords)) => {
                let keywords = keywords.join(&HeldKeywords::default());
                Ty::partial_of_either(a, named, *held, keywords)
            }
            // A value either may be, open when one is (the items of `[self.kind(), Writer]`).
            (Ty::Open(_), _) | (_, Ty::Open(_)) => (self.through_open().join(other.through_open()))
                .map(|t| t.opened_as(self.marked().max(other.marked()))),
            // Either coroutine may be awaited: the result is either declared result.
            (Ty::Coroutine(a), Ty::Coroutine(b)) => a.join(b).map(|t| Ty::Coroutine(Box::new(t))),
            // Catalog awaitables carry their awaited result: join by it (EFF107 only misses).
            (Ty::Coroutine(a), b) | (b, Ty::Coroutine(a)) => a.join(b),
            // Instances of more than `MAX_UNION` classes only where one side has them all: a
            // declared union joined with a value of one of its classes is that union.
            _ => match (self.members(), other.members()) {
                (a, b) if !a.is_empty() && !b.is_empty() => {
                    let most = MAX_UNION.max(a.len()).max(b.len());
                    Ty::of_members_up_to(a.iter().chain(b).cloned(), most)
                }
                _ => None,
            },
        }
    }

    fn depth(&self) -> usize {
        match self {
            Ty::Inst(o) => 1 + o.args.depth(),
            Ty::Union(os) => 1 + os.iter().map(|o| o.args.depth()).max().unwrap_or(0),
            Ty::Partial(t, ..) | Ty::Coroutine(t) => 1 + t.depth(),
            Ty::Open(t) => 1 + t.0.depth(),
            Ty::Ref(_)
            | Ty::Class(_)
            | Ty::Super(_)
            | Ty::SelfType
            | Ty::OneOf(_)
            | Ty::Getter(_) => 1,
        }
    }

    /// The named objects a value is one of: one for a named object, those of a [`Ty::OneOf`].
    pub(crate) fn named(&self) -> &[String] {
        match self {
            Ty::Ref(fqn) => std::slice::from_ref(fqn),
            Ty::OneOf(fqns) => fqns,
            _ => &[],
        }
    }

    /// A partial object holding `held` and `keywords` of one of the named objects `a` and `b`
    /// name, when both name some.
    fn partial_of_either(a: &Ty, b: &Ty, held: Held, keywords: HeldKeywords) -> Option<Ty> {
        if a.named().is_empty() || b.named().is_empty() {
            return None;
        }
        let callable = Ty::one_of(a.named().iter().chain(b.named()).cloned())?;
        Some(Ty::Partial(Box::new(callable), held, keywords))
    }

    /// The value that is one of the named objects `fqns`: one of them, a [`Ty::OneOf`] of at
    /// most [`MAX_NAMED`], or `None` for none or more. How many of them a call follows is the
    /// call's to decide (`resolver::CHA_CANDIDATE_LIMIT`).
    pub(crate) fn one_of(fqns: impl IntoIterator<Item = String>) -> Option<Ty> {
        let mut out: Vec<String> = fqns.into_iter().collect();
        out.sort();
        out.dedup();
        match out.len() {
            1 => out.pop().map(Ty::Ref),
            n if (2..=MAX_NAMED).contains(&n) => Some(Ty::OneOf(out.into())),
            _ => None,
        }
    }
}

impl Args {
    /// `Items(item)`, without tracking an unknown item.
    pub(crate) fn items(item: Elem) -> Self {
        match item {
            Elem::Unknown => Args::None,
            item => Args::Items(Box::new(item)),
        }
    }

    /// `Map(key, value)`, without tracking a mapping of unknown keys to unknown values.
    pub(crate) fn map(key: Elem, value: Elem) -> Self {
        match (key, value) {
            (Elem::Unknown, Elem::Unknown) => Args::None,
            (k, v) => Args::Map(Box::new(k), Box::new(v)),
        }
    }

    /// `Result(result)`, without tracking an unknown result.
    pub(crate) fn result(result: Elem) -> Self {
        match result {
            Elem::Unknown => Args::None,
            result => Args::Result(Box::new(result)),
        }
    }

    /// `Returns(result)` when calling the value gives an instance of one class or one class
    /// object, open or not ([`Ty::opened`]): a union, `Any`, `object`, and an unknown result say
    /// nothing of the class (the annotation leaves a result that may be `None` unknown,
    /// `resolver::ModuleDecls::admits_none`).
    pub(crate) fn returns(result: Option<Ty>) -> Self {
        match result {
            Some(Ty::Inst(o)) if crate::resolver::of_any_class(&o.class) => Args::None,
            Some(t @ (Ty::Inst(_) | Ty::Class(_) | Ty::SelfType)) => Args::Returns(Box::new(t)),
            Some(t @ Ty::Open(_)) if matches!(t.through_open(), Ty::Class(_)) => {
                Args::Returns(Box::new(t))
            }
            _ => Args::None,
        }
    }

    /// `Fields(fields)`, without tracking an instance whose fields all hold values of their
    /// declared types.
    pub(crate) fn fields(fields: Box<[(Box<str>, Elem)]>) -> Self {
        if fields.is_empty() {
            Args::None
        } else {
            Args::Fields(fields)
        }
    }

    /// `TypeArgs(args)`, without tracking arguments that are all unknown.
    pub(crate) fn type_args(args: Vec<Elem>) -> Self {
        if args.iter().all(|a| *a == Elem::Unknown) {
            Args::None
        } else {
            Args::TypeArgs(args)
        }
    }

    /// What the instance holds in its field `name` ([`Args::Fields`]): `None` when it is not
    /// listed.
    pub(crate) fn field(&self, name: &str) -> Option<&Elem> {
        match self {
            Args::Fields(fs) => fs.iter().find(|(n, _)| &**n == name).map(|(_, e)| e),
            _ => None,
        }
    }

    /// The arguments with `f` applied to every tracked type (an item `f` gives none for is
    /// unknown).
    pub(crate) fn map_elems(&self, f: impl Fn(&Ty) -> Option<Ty>) -> Args {
        self.map_keyed(&f, &f)
    }

    /// [`Self::map_elems`] with `key` for the keys of a mapping.
    fn map_keyed(&self, key: impl Fn(&Ty) -> Option<Ty>, f: impl Fn(&Ty) -> Option<Ty>) -> Args {
        let elem = |e: &Elem| e.map(&f);
        match self {
            Args::None => Args::None,
            Args::Items(e) => Args::Items(Box::new(elem(e))),
            Args::Map(k, v) => Args::Map(Box::new(k.map(&key)), Box::new(elem(v))),
            Args::Tuple(es) => Args::Tuple(es.iter().map(elem).collect()),
            Args::Result(e) => Args::Result(Box::new(elem(e))),
            Args::Fields(fs) => {
                Args::Fields(fs.iter().map(|(n, e)| (n.clone(), elem(e))).collect())
            }
            Args::Returns(t) => Args::returns(f(t)),
            Args::TypeArgs(es) => Args::type_args(es.iter().map(elem).collect()),
        }
    }

    /// The items iterating an instance with these arguments yields (none tracked for a future,
    /// which yields itself while it waits).
    pub(crate) fn item(&self) -> Elem {
        match self {
            Args::None
            | Args::Result(_)
            | Args::Fields(_)
            | Args::Returns(_)
            | Args::TypeArgs(_) => Elem::Unknown,
            Args::Items(e) | Args::Map(e, _) => (**e).clone(),
            Args::Tuple(es) => es.iter().fold(Elem::Empty, |acc, e| acc.join(e)),
        }
    }

    fn join(&self, other: &Args) -> Args {
        match (self, other) {
            (Args::Map(k1, v1), Args::Map(k2, v2)) => {
                Args::Map(Box::new(k1.join(k2)), Box::new(v1.join(v2)))
            }
            (Args::Tuple(a), Args::Tuple(b)) if a.len() == b.len() => {
                Args::Tuple(a.iter().zip(b).map(|(x, y)| x.join(y)).collect())
            }
            (Args::Items(_) | Args::Tuple(_), Args::Items(_) | Args::Tuple(_)) => {
                Args::items(self.item().join(&other.item()))
            }
            (Args::Result(a), Args::Result(b)) => Args::result(a.join(b)),
            (Args::Returns(a), Args::Returns(b)) => Args::returns(a.join(b)),
            (Args::TypeArgs(a), Args::TypeArgs(b)) if a.len() == b.len() => {
                Args::type_args(a.iter().zip(b).map(|(x, y)| x.join(y)).collect())
            }
            // A field one of them leaves to its declared type is the declared type's.
            (Args::Fields(a), Args::Fields(b)) => {
                let joined: Box<[(Box<str>, Elem)]> = a
                    .iter()
                    .filter_map(|(name, x)| {
                        let (_, y) = b.iter().find(|(other, _)| other == name)?;
                        Some((name.clone(), x.join(y))).filter(|(_, e)| *e != Elem::Unknown)
                    })
                    .collect();
                Args::fields(joined)
            }
            _ => Args::None,
        }
    }

    fn depth(&self) -> usize {
        match self {
            Args::None => 0,
            Args::Items(e) | Args::Result(e) => e.depth(),
            Args::Map(k, v) => k.depth().max(v.depth()),
            Args::Tuple(es) | Args::TypeArgs(es) => es.iter().map(Elem::depth).max().unwrap_or(0),
            Args::Fields(fs) => fs.iter().map(|(_, e)| e.depth()).max().unwrap_or(0),
            Args::Returns(t) => t.depth(),
        }
    }

    /// The arguments, or none when they nest deeper than [`MAX_DEPTH`].
    fn within_depth(self) -> Self {
        if self.depth() > MAX_DEPTH {
            Args::None
        } else {
            self
        }
    }
}

impl Elem {
    /// A tracked type, or unknown items.
    pub(crate) fn of(ty: Option<Ty>) -> Self {
        ty.map_or(Elem::Unknown, Elem::Of)
    }

    /// The type of an item, when it is known.
    pub(crate) fn ty(self) -> Option<Ty> {
        match self {
            Elem::Of(t) => Some(t),
            Elem::Empty | Elem::Unknown => None,
        }
    }

    /// [`Self::ty`], of items that stay where they are.
    fn known(&self) -> Option<&Ty> {
        match self {
            Elem::Of(t) => Some(t),
            Elem::Empty | Elem::Unknown => None,
        }
    }

    /// The items with `f` of their type (unknown where `f` gives none).
    fn map(&self, f: impl Fn(&Ty) -> Option<Ty>) -> Self {
        match self {
            Elem::Of(t) => Elem::of(f(t)),
            Elem::Empty | Elem::Unknown => self.clone(),
        }
    }

    pub(crate) fn join(&self, other: &Elem) -> Elem {
        match (self, other) {
            (Elem::Empty, e) | (e, Elem::Empty) => e.clone(),
            (Elem::Of(a), Elem::Of(b)) => Elem::of(a.join(b)),
            _ => Elem::Unknown,
        }
    }

    fn depth(&self) -> usize {
        match self {
            Elem::Of(t) => t.depth(),
            Elem::Empty | Elem::Unknown => 0,
        }
    }
}

/// The kinds of builtin container whose changes in place heki types item by item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    /// A list or a deque.
    Sequence,
    Set,
    /// A dict, also an ordered one or one with a default.
    Map,
}

/// A change in place of an object (`heki_ir::FnIndex::changes_in_place`).
pub(crate) enum Change<'i> {
    /// `obj.method(...)`; `starred` when an argument is unpacked (`*xs`, `**kw`).
    Method {
        method: &'i str,
        args: &'i [VarId],
        kwargs: &'i [(Option<String>, VarId)],
        starred: bool,
    },
    /// An in-place operator, with its right operand (`obj += xs`).
    Operator(BinOpKind, VarId),
    /// `obj[index] = value`.
    ItemStore { index: VarId, value: VarId },
}

impl<'i> Change<'i> {
    /// The change `kind` makes, with the variable holding the object it changes.
    pub(crate) fn of(kind: &'i InstKind) -> Option<(VarId, Self)> {
        Some(match kind {
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => {
                let starred = star_from.is_some() || kwargs.iter().any(|(k, _)| k.is_none());
                let change = Change::Method {
                    method,
                    args,
                    kwargs,
                    starred,
                };
                (*recv, change)
            }
            InstKind::BinOp {
                op,
                lhs,
                rhs,
                in_place: true,
                ..
            } => (*lhs, Change::Operator(*op, *rhs)),
            InstKind::SubscriptStore {
                obj, index, value, ..
            } => (
                *obj,
                Change::ItemStore {
                    index: *index,
                    value: *value,
                },
            ),
            _ => return None,
        })
    }
}

/// The types of the operands of a [`Change`], as the code typing it knows them.
pub(crate) trait Operands {
    /// The type of the value `v` holds, as an item.
    fn operand_item(&self, v: VarId) -> Elem;

    /// The items iterating the value `v` holds yields.
    fn operand_items(&self, v: VarId) -> Elem {
        items_of(self.operand_item(v))
    }

    /// The keys and values of the mapping `v` holds.
    fn operand_entries(&self, v: VarId) -> (Elem, Elem) {
        entries_of(self.operand_item(v))
    }
}

/// The items iterating a value of type `value` yields.
pub(crate) fn items_of(value: Elem) -> Elem {
    match value {
        Elem::Of(Ty::Inst(o)) if o.args != Args::None => o.args.item(),
        Elem::Empty => Elem::Empty,
        _ => Elem::Unknown,
    }
}

/// The keys and values of a mapping of type `value`.
pub(crate) fn entries_of(value: Elem) -> (Elem, Elem) {
    match value {
        Elem::Of(Ty::Inst(Obj {
            args: Args::Map(k, v),
            ..
        })) => (*k, *v),
        Elem::Empty => (Elem::Empty, Elem::Empty),
        _ => (Elem::Unknown, Elem::Unknown),
    }
}

impl Container {
    /// The kind of an instance of `class`, when it is one.
    pub(crate) fn of_class(class: &str) -> Option<Self> {
        match class {
            "builtins.list" | "collections.deque" => Some(Self::Sequence),
            "builtins.set" => Some(Self::Set),
            "builtins.dict" | "collections.OrderedDict" | "collections.defaultdict" => {
                Some(Self::Map)
            }
            _ => None,
        }
    }

    /// The kind of a display of `kind` (`[...]`, `{...}`), when it is one.
    pub(crate) fn of_display(kind: BuiltinKind) -> Option<Self> {
        match kind {
            BuiltinKind::List => Some(Self::Sequence),
            BuiltinKind::Set => Some(Self::Set),
            BuiltinKind::Dict => Some(Self::Map),
            _ => None,
        }
    }

    /// What `change` adds to a container of this kind (`of` types its operands): the items of a
    /// sequence or a set (and `Empty`), or the keys and values of a mapping. An unpacked
    /// argument adds what heki cannot type. `None` when the kind has no such method or operator,
    /// or the call passes arguments the method does not take: the change raises, unless a
    /// subclass defines it.
    pub(crate) fn added(self, change: &Change<'_>, of: &impl Operands) -> Option<(Elem, Elem)> {
        use Container::{Map, Sequence, Set};
        let items = |e: Elem| Some((e, Elem::Empty));
        match *change {
            Change::Method {
                method,
                args,
                kwargs,
                starred,
            } => {
                let methods: &[&str] = match self {
                    Sequence => &["append", "appendleft", "extend", "extendleft", "insert"],
                    Set => &["add", "update", "symmetric_difference_update"],
                    Map => &["setdefault", "update"],
                };
                if !methods.contains(&method) {
                    return None;
                }
                if starred {
                    return Some((Elem::Unknown, Elem::Unknown));
                }
                match (self, method, args) {
                    (Map, "update", [] | [_]) => {
                        let (mut keys, mut values) = args
                            .first()
                            .map_or((Elem::Empty, Elem::Empty), |m| of.operand_entries(*m));
                        for (_, v) in kwargs {
                            keys = keys.join(&Elem::Of(Ty::inst("builtins.str")));
                            values = values.join(&of.operand_item(*v));
                        }
                        Some((keys, values))
                    }
                    _ if !kwargs.is_empty() => None,
                    (Sequence, "append" | "appendleft", [v])
                    | (Sequence, "insert", [_, v])
                    | (Set, "add", [v]) => items(of.operand_item(*v)),
                    (Sequence, "extend" | "extendleft", [xs])
                    | (Set, "symmetric_difference_update", [xs]) => items(of.operand_items(*xs)),
                    (Set, "update", xss) => items(
                        xss.iter()
                            .fold(Elem::Empty, |acc, xs| acc.join(&of.operand_items(*xs))),
                    ),
                    (Map, "setdefault", [k, v]) => Some((of.operand_item(*k), of.operand_item(*v))),
                    // The value is `None`, which types nothing.
                    (Map, "setdefault", [k]) => Some((of.operand_item(*k), Elem::Empty)),
                    _ => None,
                }
            }
            Change::Operator(op, rhs) => match (self, op) {
                (Sequence, BinOpKind::Add) | (Set, BinOpKind::BitOr | BinOpKind::BitXor) => {
                    items(of.operand_items(rhs))
                }
                (Sequence, BinOpKind::Mult) | (Set, BinOpKind::BitAnd | BinOpKind::Sub) => {
                    Some((Elem::Empty, Elem::Empty))
                }
                (Map, BinOpKind::BitOr) => Some(of.operand_entries(rhs)),
                _ => None,
            },
            Change::ItemStore { index, value } => match self {
                // A list takes an integer or a slice (a tuple of its bounds, or `slice(...)`),
                // which stores the items of the value.
                Sequence => {
                    let sliced = matches!(
                        of.operand_item(index),
                        Elem::Of(Ty::Inst(o)) if matches!(o.class.as_str(), "builtins.tuple" | "builtins.slice")
                    );
                    items(if sliced {
                        of.operand_items(value)
                    } else {
                        of.operand_item(value)
                    })
                }
                Map => Some((of.operand_item(index), of.operand_item(value))),
                Set => None,
            },
        }
    }
}

/// What changes in place add to an object, for each kind of container it may be
/// ([`Container::added`], `Unknown` where the kind has no such change).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Added {
    pub sequence: Elem,
    pub set: Elem,
    pub keys: Elem,
    pub values: Elem,
}

impl Added {
    /// What changes heki cannot type add.
    pub(crate) fn unknown() -> Self {
        Self {
            sequence: Elem::Unknown,
            set: Elem::Unknown,
            keys: Elem::Unknown,
            values: Elem::Unknown,
        }
    }

    /// What `change` adds, to whichever kind of container its object is.
    pub(crate) fn of(change: &Change<'_>, of: &impl Operands) -> Self {
        let unknown = (Elem::Unknown, Elem::Unknown);
        let added = |kind: Container| kind.added(change, of).unwrap_or(unknown.clone());
        let (keys, values) = added(Container::Map);
        Self {
            sequence: added(Container::Sequence).0,
            set: added(Container::Set).0,
            keys,
            values,
        }
    }
}

/// What no change adds.
impl Default for Added {
    fn default() -> Self {
        Self {
            sequence: Elem::Empty,
            set: Elem::Empty,
            keys: Elem::Empty,
            values: Elem::Empty,
        }
    }
}

impl Join for Added {
    fn join(&mut self, other: &Self) -> bool {
        let joined = Added {
            sequence: self.sequence.join(&other.sequence),
            set: self.set.join(&other.set),
            keys: self.keys.join(&other.keys),
            values: self.values.join(&other.values),
        };
        let grew = joined != *self;
        *self = joined;
        grew
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getter_literals_are_read_only_while_they_fit() {
        let wide = (0..MAX_NAMED + 1).map(|_| panic!("the arity excludes this getter"));
        assert_eq!(Getter::made(Getter::ITEMS, wide), None);

        let mut read = 0;
        let repeated = (0..MAX_NAMED).map(|_| {
            read += 1;
            Some(LiteralValue::Str(
                "a".repeat(heki_ir::walk::Budget::MIN_STEPS / 2),
            ))
        });
        assert_eq!(Getter::made(Getter::ATTRS, repeated), None);
        assert_eq!(read, 2);
    }

    fn list(item: Elem) -> Ty {
        Ty::container("builtins.list", Args::items(item))
    }

    #[test]
    fn the_annotation_of_a_tuple_of_any_length_speaks_of_each_place() {
        let jobs = || Elem::Of(list(Elem::Of(Ty::inst("m.Job"))));
        let held = Ty::container("builtins.tuple", Args::Tuple(vec![jobs(), jobs()]));
        let annotated = Ty::container("builtins.tuple", Args::items(jobs()));
        assert_eq!(held.container_handed_on(Some(&annotated)), held);
        assert_ne!(held.container_handed_on(None), held);
    }

    #[test]
    fn joins_keep_shared_classes_and_merge_container_arguments() {
        let model = Ty::inst("m.Model");
        let field = Ty::inst("m.Field");
        assert_eq!(model.join(&model), Some(model.clone()));
        // Instances of a few classes are a union, sorted by class; of more, nothing.
        let both = model.join(&field).unwrap();
        assert_eq!(
            both.members()
                .iter()
                .map(|o| o.class.as_str())
                .collect::<Vec<_>>(),
            ["m.Field", "m.Model"]
        );
        assert_eq!(field.join(&model), Some(both.clone()));
        assert_eq!(both.join(&model), Some(both.clone()));
        let three = both.join(&Ty::inst("m.Node")).unwrap();
        assert_eq!(three.members().len(), 3);
        assert_eq!(three.join(&Ty::inst("m.Tree")), None);
        assert_eq!(both.obj(), None);
        assert_eq!(
            Ty::Ref("m.f".into()).join(&Ty::Ref("m.f".into())),
            Some(Ty::Ref("m.f".into()))
        );
        assert_eq!(Ty::Ref("m.f".into()).join(&model), None);
        // Coroutines join what awaiting them gives.
        let coroutine = |t: &Ty| Ty::Coroutine(Box::new(t.clone()));
        assert_eq!(
            coroutine(&model).join(&coroutine(&field)),
            Some(coroutine(&both))
        );
        assert_eq!(
            coroutine(&three).join(&coroutine(&Ty::inst("m.Tree"))),
            None
        );
        // A coroutine and another value join by the coroutine's result.
        assert_eq!(coroutine(&model).join(&model), Some(model.clone()));
        assert_eq!(field.join(&coroutine(&model)), Some(both.clone()));
        // An empty display has no items: it takes the other side's items.
        let models = list(Elem::Of(model.clone()));
        assert_eq!(list(Elem::Empty).join(&models), Some(models.clone()));
        assert_eq!(
            models.join(&list(Elem::Of(field.clone()))),
            Some(list(Elem::Of(both)))
        );
        // Mappings join keys and values; tuples join by position, or become item lists.
        let map = |v: &Ty| {
            Ty::container(
                "builtins.dict",
                Args::Map(Box::new(Elem::Unknown), Box::new(Elem::Of(v.clone()))),
            )
        };
        assert_eq!(map(&model).join(&map(&model)), Some(map(&model)));
        let pair = |a: &Ty, b: &Ty| {
            Ty::container(
                "builtins.tuple",
                Args::Tuple(vec![Elem::Of(a.clone()), Elem::Of(b.clone())]),
            )
        };
        assert_eq!(
            pair(&model, &field).join(&pair(&model, &field)),
            Some(pair(&model, &field))
        );
        let single = Ty::container("builtins.tuple", Args::Tuple(vec![Elem::Of(model.clone())]));
        assert_eq!(
            single.join(&pair(&model, &model)),
            Some(Ty::container(
                "builtins.tuple",
                Args::items(Elem::Of(model.clone()))
            ))
        );
        assert_eq!(
            map(&model).join(&Ty::container(
                "builtins.dict",
                Args::items(Elem::Of(model.clone()))
            )),
            Some(Ty::inst("builtins.dict"))
        );
        // Futures join their results; one whose result is not tracked, or not known, has none.
        let future = |result: Elem| Ty::container("asyncio.Future", Args::result(result));
        assert_eq!(
            future(Elem::Of(model.clone())).join(&future(Elem::Of(field.clone()))),
            Some(future(Elem::Of(model.join(&field).unwrap())))
        );
        assert_eq!(
            future(Elem::Empty).join(&future(Elem::Of(model.clone()))),
            Some(future(Elem::Of(model.clone())))
        );
        assert_eq!(future(Elem::Unknown), Ty::inst("asyncio.Future"));
        assert_eq!(
            future(Elem::Of(model.clone())).join(&Ty::inst("asyncio.Future")),
            Some(Ty::inst("asyncio.Future"))
        );
        assert_eq!(
            future(Elem::Of(Ty::SelfType)).bind_self(Some(&model)),
            Some(future(Elem::Of(model)))
        );
    }

    #[test]
    fn named_objects_keep_through_member_maps() {
        let f = Ty::Ref("m.f".into());
        assert_eq!(f.bind_self(None), Some(f.clone()));
        assert_eq!(f.map_members(|_| None), Some(f.clone()));
        assert!(f.members().is_empty());
        assert_eq!(Ty::SelfType.bind_self(None), None);
        assert_eq!(Ty::of_members(Vec::new()), None);
        // A union whose member maps to nothing is nothing.
        let both = Ty::inst("m.A").join(&Ty::inst("m.B")).unwrap();
        assert_eq!(both.map_members(|_| None), None);
        assert_eq!(both.depth(), 1);
        assert_eq!(f.depth(), 1);
        assert_eq!(
            Ty::Partial(Box::new(f.clone()), Held::Nothing, HeldKeywords::default()).depth(),
            2
        );
        // A partial object joins a named object or another partial object of a named object
        // into one of their callables, holding the most either holds; one of a partial object,
        // nothing.
        let partial = |callable: &Ty, held| {
            Ty::Partial(Box::new(callable.clone()), held, HeldKeywords::default())
        };
        let g = Ty::Ref("m.g".to_owned());
        let either = Ty::one_of(["m.f".to_owned(), "m.g".to_owned()]).unwrap();
        assert_eq!(
            partial(&f, Held::Keywords).join(&partial(&g, Held::Nothing)),
            Some(partial(&either, Held::Keywords))
        );
        assert_eq!(
            g.join(&partial(&f, Held::Positions)),
            Some(partial(&either, Held::Positions))
        );
        assert_eq!(
            partial(&f, Held::Nothing).join(&g),
            Some(partial(&either, Held::Nothing))
        );
        let nested = partial(&partial(&f, Held::Nothing), Held::Nothing);
        assert_eq!(nested.join(&partial(&g, Held::Nothing)), None);
        assert_eq!(list(Elem::Of(f.clone())).depth(), 2);
        // A value is one of the named objects it names: one, those of a choice, none for an
        // instance. One name is that object; more are a choice, up to a table's entries; none
        // or more, nothing.
        let names = |n: usize| (0..n).map(|i| format!("m.f{i}"));
        let choice = Ty::one_of(names(2).rev()).unwrap();
        assert_eq!(choice, Ty::OneOf(names(2).collect()));
        assert_eq!(f.named(), ["m.f"]);
        assert_eq!(choice.named(), ["m.f0", "m.f1"]);
        assert!(Ty::inst("m.A").named().is_empty());
        assert_eq!(Ty::one_of(["m.f".to_owned(), "m.f".to_owned()]), Some(f));
        assert_eq!(Ty::one_of(names(0)), None);
        assert_eq!(Ty::one_of(names(100)).unwrap().named().len(), 100);
        assert_eq!(Ty::one_of(names(MAX_NAMED + 1)), None);
    }

    #[test]
    fn nesting_beyond_the_depth_limit_drops_the_arguments() {
        let mut ty = Ty::inst("m.Model");
        for _ in 0..MAX_DEPTH {
            ty = list(Elem::Of(ty));
        }
        assert!(matches!(&ty, Ty::Inst(o) if o.args != Args::None));
        assert_eq!(list(Elem::Of(ty)), Ty::inst("builtins.list"));
        assert_eq!(
            Ty::container("builtins.tuple", Args::Tuple(Vec::new())).obj(),
            Some(&Obj {
                class: "builtins.tuple".into(),
                args: Args::Tuple(Vec::new()),
                unlocked: false,
                open: None,
                excluded: Excluded::default(),
            })
        );
        assert_eq!(Ty::Super("m.C".into()).obj(), None);
        assert!(generic("typing.Mapping").is_some());
        assert_eq!(
            typing_generic("Iterable").as_deref(),
            Some("typing.Iterable")
        );
        assert_eq!(typing_generic("Model"), None);
    }
}
