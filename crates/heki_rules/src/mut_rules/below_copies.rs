//! `MUT115` (`shallow-copy-nested-mutation`): an in-place change of an object below a shallow
//! copy the function made of state that outlives the call. The copy holds the same object as
//! the copied value, so the change is seen through the original too.
//!
//! The copies and what they share are `heki_effect::readonly`'s, the table `MUT202` reads
//! ([`readonly::call_derivation`], [`readonly::display_copies`], [`readonly::subscript_step`]);
//! [`Mut202Fn`] holds the function's values and calls. A report is exact when every premise of
//! the rule page holds ([`Mut202Fn::exact_below_copy`]), heuristic otherwise.

use super::{CallInst, CallParts, Mut202Fn, attr_writes, mutable_builtin, site_call};
use crate::CallHop;
use heki_diagnostics::Diagnostic;
use heki_effect::fresh::{self, Source};
use heki_effect::readonly::{self, ContainerKind, Derivation, ReturnStep};
use heki_effect::{Callee, Val};
use heki_ir::walk::{Budget, Closure, Def, Facts, Join, Sparse, Use, Visit, fixpoint, reach};
use heki_ir::{BlockId, DictEntry, Inst, InstKind, Terminator, VarId};
use heki_kb::CopyDepth;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

/// The builtin functions that only read the values they are handed (and build new ones from
/// them): a copy handed to one keeps the objects it holds.
const READING_BUILTINS: &[&str] = &[
    "builtins.len",
    "builtins.isinstance",
    "builtins.bool",
    "builtins.str",
    "builtins.repr",
    "builtins.print",
    "builtins.sorted",
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "builtins.dict",
    "builtins.iter",
    "builtins.enumerate",
    "builtins.zip",
    "builtins.reversed",
    "builtins.any",
    "builtins.all",
    "builtins.sum",
    "builtins.min",
    "builtins.max",
    "builtins.id",
    "builtins.type",
    "builtins.hash",
    "builtins.format",
];

/// The methods of a builtin container that only read it.
const READING_METHODS: &[&str] = &[
    "get",
    "keys",
    "values",
    "items",
    "copy",
    "count",
    "index",
    "__len__",
    "__contains__",
];

/// How a copy is made, as far as its exact claim cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyKind {
    /// A builtin container's copy (`x.copy()`, `dict(x)`, `{**x}`, `[*x]`, `x[:]`): the new
    /// container is the builtin `made`, and it reads the copied container through `reads`
    /// (looked up `by_name` for `x.copy()`, called implicitly otherwise).
    Container {
        made: Option<ContainerKind>,
        reads: &'static [&'static str],
        by_name: bool,
    },
    /// `copy.copy(x)` of an instance.
    CopyCopy,
    /// `model_copy()` of a pydantic model ([`heki_kb`] entry `pydantic.BaseModel.model_copy`).
    ModelCopy,
    /// Any other shallow copy (a catalog copy sanitizer, `copy.replace`,
    /// `dataclasses.replace`, a copy method of a library class): heuristic only.
    Other,
}

/// A shallow copy the function makes of the value `copied`.
struct CopySite<'a> {
    inst: &'a Inst,
    dst: VarId,
    copied: VarId,
    kind: CopyKind,
    /// How the message names it (`` `dict(...)` ``, `` `.copy()` ``).
    text: &'static str,
    /// The attributes the copy is given values of its own when it is made (`replace(x, f=v)`,
    /// `model_copy(update={"f": v})`); `None` when heki cannot read their names (`**kw`, an
    /// `update` mapping that is no dict display with constant keys).
    given: Option<BTreeSet<String>>,
    /// Every keyword of the call is one heki reads (a `deep=` it cannot evaluate may copy
    /// deeply).
    keywords_known: bool,
}

impl CopySite<'_> {
    /// Whether the copy may share what the copied value holds at an attribute
    /// ([`Step::AttrHolder`]).
    fn shares_attributes(&self) -> bool {
        !matches!(self.kind, CopyKind::Container { .. })
    }
}

/// One level of a copy: what the first load from the copy reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Level {
    /// An item under the constant key (`None`: a key heki cannot read, an index).
    Key(Option<String>),
    Attr(String),
}

/// A step of [`Mut202Fn::copies_below`]: the object a value holds is below a copy, or the value
/// is a copy (or below one), whose parts are then below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Step {
    Below,
    Holder,
    /// A holder whose part is read as an attribute. A builtin container holds nothing at an
    /// attribute, so a copy read this way is no builtin container's copy, and a copy method
    /// of another class copies as deeply as that class makes it.
    AttrHolder,
}

impl Step {
    fn holds(self) -> bool {
        self != Self::Below
    }
}

/// What a value's object is to the copies of the function on every path to its use
/// ([`Mut202Fn::held`]): one of the copies, or an object one holds, read from it by the plain
/// load `first` (the level the copy holds it at).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Copy(usize),
    Below { site: usize, first: VarId },
}

/// A class decision `MUT115` asks ([`Mut202Fn::class_answer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ClassQuestion {
    /// `ProjectDecls::method_not_overridden` (looked up by name or not).
    NotOverridden(bool),
    /// No copy hook (`copy.copy`).
    CopyHooks,
    /// No `__copy__` or `model_copy` (pydantic's `model_copy`).
    ModelCopyHooks,
    /// `ProjectDecls::attr_read_finds_stored`.
    Read,
    /// `ProjectDecls::attr_store_on_instance`.
    Store,
}

/// The class decisions asked so far in one module's check, each decided once: the declarations
/// it reads are recorded with the first ask, which the check of the module makes.
#[derive(Default)]
pub(super) struct ClassAnswers {
    answers: RefCell<FxHashMap<(ClassQuestion, String, String), bool>>,
}

/// The facts of `MUT115` for one function, built on the first need.
pub(super) struct BelowCopies<'a> {
    sites: Vec<CopySite<'a>>,
    by_dst: FxHashMap<VarId, usize>,
    /// `site -> (any path, every path)`: the copied value may be, and is, state that outlives
    /// the call.
    borrowed: Vec<(bool, bool)>,
    /// What each value's object may be ([`Mut202Fn::borrowed`]): state that outlives the call
    /// on some path, and something else (or a load that may run code) on some path.
    origins: Closure<VarId, (bool, bool)>,
    may: Closure<(VarId, Step), Witness>,
    /// What each value holds of the copies on every path ([`Mut202Fn::held_facts`]).
    held: OnceCell<FxHashMap<VarId, MustHeld>>,
    /// The uses of each copy root ([`Mut202Fn::copy_uses`]) and the stores into it
    /// ([`Mut202Fn::stores_into`]), built on the first need.
    uses: RefCell<FxHashMap<VarId, Rc<CopyUses>>>,
    stores: RefCell<FxHashMap<VarId, Rc<Stores>>>,
    /// The uses handing on each new object a store gives a copy ([`Mut202Fn::handed`]).
    handed: RefCell<FxHashMap<VarId, Rc<Handed>>>,
    budget: Budget,
}

/// The uses of a copy root and of the copies of the reference to it, each with the value it
/// uses; `complete` unless the walk ran past the budget.
struct CopyUses {
    uses: Vec<(VarId, Use)>,
    complete: bool,
}

/// The stores into one object, by level: each one's block and index in the block; whether one
/// stores an item (under any key); the item stores and appends that name their item by a value
/// ([`Given`]), by that item; where the object may be given other items ([`Kills`]); and where
/// an object it holds may be ([`Mut202Fn::below_kills`]).
#[derive(Default)]
struct Stores {
    by_level: FxHashMap<Level, Vec<(BlockId, u32)>>,
    items: bool,
    by_value: FxHashMap<GivenItem, Vec<Given>>,
    kills: Kills,
    below: Kills,
}

/// A store that names its item by a value ([`GivenItem`]): its block and index in the block,
/// whether it stores a new object the copied value cannot reach ([`Mut202Fn::unshared`]), and
/// whether every object that one holds is new too ([`Mut202Fn::new_all_the_way`]).
struct Given {
    at: (BlockId, u32),
    new: bool,
    new_below: bool,
}

/// The item a [`Given`] store names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GivenItem {
    /// The item under a key value: the end of its chain of copies.
    Key(VarId),
    /// The item under an integer constant.
    Index(i64),
    /// The last item of a builtin list (`append`), which `c[-1]` reads.
    Last,
}

/// The uses of an object that may give it other items or hand it to other code
/// ([`Mut202Fn::kills`]): per block, the indexes of such instructions, sorted, and the blocks
/// that strictly dominate a block holding one (an instruction or a phi). `complete` unless the
/// uses or the walk ran past the budget.
#[derive(Default)]
struct Kills {
    in_block: FxHashMap<BlockId, Vec<u32>>,
    above: FxHashSet<BlockId>,
    complete: bool,
}

impl Kills {
    /// Whether one of them may run between the instruction at `from` and the one at `to`, which
    /// `from` dominates, or anywhere when the uses are incomplete. Every path from `from` to `to`
    /// that does not pass `from` again runs in its block after it and in blocks its block
    /// dominates: a block on it that `from`'s block did not dominate would let a path from the
    /// entry reach `to` around `from`.
    fn between(&self, (from, index): (BlockId, u32), to: (BlockId, u32)) -> bool {
        let next = self.in_block.get(&from).and_then(|at| {
            let i = at.partition_point(|k| *k <= index);
            at.get(i).copied()
        });
        !self.complete
            || if from == to.0 {
                next.is_some_and(|k| k < to.1)
            } else {
                next.is_some() || self.above.contains(&from)
            }
    }
}

/// The uses of a new object that may hand it to other code ([`Mut202Fn::handed`]): per block,
/// the indexes of such instructions, sorted, and how many such uses there are in all, phis
/// included. `complete` unless the uses ran past the budget.
#[derive(Default)]
struct Handed {
    in_block: FxHashMap<BlockId, Vec<u32>>,
    count: usize,
    complete: bool,
}

/// The first of the copies (by position) whose parts a value may be ([`Mut202Fn::copies_below`]):
/// one witness is all a report names, and keeping one keeps every fact the same size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Witness(Option<usize>);

impl Join for Witness {
    fn join(&mut self, other: &Self) -> bool {
        let first = match (self.0, other.0) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let grew = first != self.0;
        self.0 = first;
        grew
    }
}

/// [`Held`] as the fact of a must-question: established, or contradicted on some path.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MustHeld {
    Known(Held),
    Conflict,
}

impl Join for MustHeld {
    fn join(&mut self, other: &Self) -> bool {
        if self == other || *self == Self::Conflict {
            return false;
        }
        *self = Self::Conflict;
        true
    }
}

impl<'a> Mut202Fn<'a> {
    /// The answer to `question` about `class` (and the attribute or method `name`), decided once
    /// per module's check.
    fn class_answer(
        &self,
        question: ClassQuestion,
        class: &str,
        name: &str,
        decide: impl FnOnce() -> bool,
    ) -> bool {
        let key = (question, class.to_owned(), name.to_owned());
        if let Some(&known) = self.classes.answers.borrow().get(&key) {
            return known;
        }
        let answer = decide();
        self.classes.answers.borrow_mut().insert(key, answer);
        answer
    }

    /// [`heki_effect::ProjectDecls::method_not_overridden`], once per module's check.
    fn not_overridden(&self, class: &str, method: &str, by_name: bool) -> bool {
        self.class_answer(ClassQuestion::NotOverridden(by_name), class, method, || {
            self.cx.decls.method_not_overridden(class, method, by_name)
        })
    }

    /// `MUT115`'s reports of the function.
    pub(super) fn below_copies(&self, out: &mut Vec<Diagnostic>) {
        if !self.cx.enabled("MUT115", self.unit) {
            return;
        }
        let facts = self.copy_facts();
        if facts.sites.is_empty() {
            return;
        }
        let memo_fills = self.below_memo_fills(&facts);
        let mut reported: FxHashSet<heki_ast::Span> = FxHashSet::default();
        for bb in &self.f.blocks {
            for (index, inst) in bb.insts.iter().enumerate() {
                let at = (bb.id, u32::try_from(index).unwrap_or(u32::MAX));
                if memo_fills.contains(&at) || reported.contains(&inst.span) {
                    continue;
                }
                if let Some((site, changed, chain)) = self.below_change(&facts, inst) {
                    reported.insert(inst.span);
                    self.report_below(out, &facts, inst, site, changed, chain);
                }
            }
        }
    }

    /// The copy facts of the function: its shallow copies of values that may outlive the call.
    fn copy_facts(&self) -> BelowCopies<'a> {
        let mut sites = Vec::new();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some(site) = self.copy_site(inst) {
                sites.push(site);
            }
        }
        let mut facts = BelowCopies {
            by_dst: sites.iter().enumerate().map(|(i, s)| (s.dst, i)).collect(),
            sites,
            borrowed: Vec::new(),
            origins: Closure::new(),
            may: Closure::new(),
            held: OnceCell::new(),
            uses: RefCell::default(),
            stores: RefCell::default(),
            handed: RefCell::default(),
            budget: Budget::of_function("MUT115 copies", self.f),
        };
        facts.borrowed = (facts.sites.iter())
            .map(|s| self.borrowed(&facts, s.copied))
            .collect();
        facts
    }

    /// The shallow copy `inst` makes, if any ([`readonly`]'s table, as `MUT202` follows it).
    fn copy_site(&self, inst: &'a Inst) -> Option<CopySite<'a>> {
        let dst = inst.kind.dst()?;
        let site = |copied, kind, text, given| CopySite {
            inst,
            dst,
            copied,
            kind,
            text,
            given,
            keywords_known: true,
        };
        match &inst.kind {
            InstKind::SubscriptLoad { obj, .. } => {
                let class = self.class_of(*obj);
                let step = readonly::subscript_step(&self.ix.shape, inst, class);
                (step == ReturnStep::SHALLOW_COPY).then(|| {
                    let kind = CopyKind::Container {
                        made: Some(ContainerKind::List),
                        reads: &["__getitem__"],
                        by_name: false,
                    };
                    site(*obj, kind, "a slice", Some(BTreeSet::new()))
                })
            }
            InstKind::DictLiteral { .. } | InstKind::AllocBuiltin { .. } => {
                let [copied] = readonly::display_copies(self.f, &inst.kind) else {
                    return None;
                };
                let (made, text) = match inst.kind {
                    InstKind::DictLiteral { .. } => (Some(ContainerKind::Dict), "`{**...}`"),
                    InstKind::AllocBuiltin {
                        kind: heki_ir::BuiltinKind::List,
                        ..
                    } => (Some(ContainerKind::List), "`[*...]`"),
                    _ => (None, "a display"),
                };
                let reads: &[&str] = &["__iter__", "keys", "__getitem__"];
                let kind = CopyKind::Container {
                    made,
                    reads,
                    by_name: false,
                };
                Some(site(*copied, kind, text, Some(BTreeSet::new())))
            }
            _ => self.call_copy(inst, dst),
        }
    }

    /// The shallow copy the call `inst` makes of its receiver or of its first argument.
    fn call_copy(&self, inst: &'a Inst, dst: VarId) -> Option<CopySite<'a>> {
        let call = self.call_of(inst)?;
        let deep = readonly::deep_copy_requested(call.kwargs, |v| {
            self.ix.shape.bool_const(v) == Some(true)
        });
        let own_items = call.args.len() > 1 || !call.kwargs.is_empty();
        let shallow = |method: Option<&str>| {
            readonly::call_derivation(method, &call.callee, self.cx.kb, deep, own_items)
                == Some(Derivation::Step(ReturnStep::SHALLOW_COPY))
        };
        let symbol = match &call.callee {
            Callee::External(s) => s.as_str(),
            _ => "",
        };
        // A function of a module (`copy.copy(x)`) is a method call on the module.
        let on_module = |recv: VarId| matches!(self.types.get(&recv), Some(Val::Ref(_)));
        let (copied, kind, text) = match call.recv {
            Some((recv, method)) if !on_module(recv) && shallow(Some(method)) => {
                let kind = if method == "model_copy" {
                    if symbol == "pydantic.BaseModel.model_copy" {
                        CopyKind::ModelCopy
                    } else {
                        CopyKind::Other
                    }
                } else if method == "copy" {
                    // A builtin container's `copy()` takes no arguments: one called with some
                    // is a method of another class, which copies as deeply as that class makes it.
                    if !(call.args.is_empty() && call.kwargs.is_empty()) {
                        return None;
                    }
                    CopyKind::Container {
                        made: None,
                        reads: &["copy"],
                        by_name: true,
                    }
                } else {
                    CopyKind::Other
                };
                let text = if method == "model_copy" {
                    "`model_copy()`"
                } else {
                    "`.copy()`"
                };
                (recv, kind, text)
            }
            _ if shallow(None) => {
                let copied = *call.args.first()?;
                let alone = call.args.len() == 1 && call.kwargs.is_empty();
                let container = |made, text| {
                    let kind = CopyKind::Container {
                        made: Some(made),
                        reads: &["__iter__", "keys", "__getitem__"],
                        by_name: false,
                    };
                    (kind, text)
                };
                let (kind, text) = match symbol {
                    "builtins.dict" if alone => container(ContainerKind::Dict, "`dict(...)`"),
                    "builtins.list" if alone => container(ContainerKind::List, "`list(...)`"),
                    "builtins.set" if alone => container(ContainerKind::Set, "`set(...)`"),
                    "copy.copy" if alone => (CopyKind::CopyCopy, "`copy.copy`"),
                    "copy.replace" => (CopyKind::Other, "`copy.replace`"),
                    "dataclasses.replace" => (CopyKind::Other, "`dataclasses.replace`"),
                    _ => (CopyKind::Other, "a shallow copy"),
                };
                (copied, kind, text)
            }
            _ => return None,
        };
        let given = self.given_attrs(&call, kind);
        let keywords_known = call.kwargs.iter().all(|(name, value)| {
            name.as_deref() != Some("deep") || self.ix.shape.bool_const(*value) == Some(false)
        });
        Some(CopySite {
            inst,
            dst,
            copied,
            kind,
            text,
            given,
            keywords_known,
        })
    }

    /// [`CopySite::given`] of a copy call: the keywords of `replace(x, f=v)`, the constant keys
    /// of `model_copy(update={...})`.
    fn given_attrs(&self, call: &CallParts<'_>, kind: CopyKind) -> Option<BTreeSet<String>> {
        let mut given = BTreeSet::new();
        for (name, value) in call.kwargs {
            match (kind, name.as_deref()) {
                (_, None) => return None,
                (CopyKind::ModelCopy, Some("deep")) => {}
                (CopyKind::ModelCopy, Some("update")) => {
                    let Some(InstKind::DictLiteral { entries, .. }) =
                        self.ix.shape.inst(*value).map(|i| &i.kind)
                    else {
                        return None;
                    };
                    for entry in entries {
                        let DictEntry::KeyValue { key, .. } = entry else {
                            return None;
                        };
                        given.insert(self.ix.shape.str_const(*key)?.to_owned());
                    }
                }
                (_, Some(name)) => {
                    given.insert(name.to_owned());
                }
            }
        }
        Some(given)
    }

    /// The class of a value's inferred type, when it is one class.
    fn class_of(&self, v: VarId) -> Option<&str> {
        match self.types.get(&v) {
            Some(Val::Inst(class, _)) => Some(class.as_str()),
            _ => None,
        }
    }

    /// Whether the value `v` may be, and is on every path, state that outlives the call: a
    /// parameter, a module global, a variable of an enclosing function, or what a plain
    /// attribute or item load reads from such state. A walk back over the definitions, each
    /// value's fact shared by the copies of the function ([`BelowCopies::origins`]); past the
    /// budget, nothing stands.
    fn borrowed(&self, facts: &BelowCopies<'a>, v: VarId) -> (bool, bool) {
        let shape = &self.ix.shape;
        let own = |w: VarId| {
            let (outlives, plain) = match shape.def(w) {
                // A fixture value every test builds itself is no state that outlives the call.
                Def::Param => (!self.is_new_fixture_value(w), true),
                Def::Phi(..) => (false, true),
                _ => shape
                    .inst(w)
                    .map_or((false, false), |inst| self.outlives_by(inst)),
            };
            (outlives, !plain)
        };
        let next = |w: VarId, out: &mut Vec<VarId>| match shape.def(w) {
            Def::Phi(b, i) => out.extend(
                (self.f.block(b).phis[i as usize].incoming.iter())
                    .filter(|(_, x)| *x != w)
                    .map(|(_, x)| *x),
            ),
            _ => out.extend(shape.inst(w).and_then(|i| self.borrowed_from(&i.kind))),
        };
        let (any, other) = facts
            .origins
            .ask(&facts.budget, v, own, next)
            .map(|fact| *fact)
            .open_means((false, true));
        (any, any && !other)
    }

    /// Whether the parameter `v` is the value of a fixture each test gets anew
    /// ([`heki_effect::TypeCtx::fixture_value_is_new`]).
    fn is_new_fixture_value(&self, v: VarId) -> bool {
        (self.f.params.iter().enumerate())
            .any(|(i, p)| p.var == v && self.tcx.fixture_value_is_new(self.f, i))
    }

    /// The value whose part the instruction `kind` reads, for [`Self::borrowed`]: the object of
    /// an attribute or item load or of `get`, or the operand of a copy of the reference.
    fn borrowed_from(&self, kind: &InstKind) -> Option<VarId> {
        match kind {
            InstKind::Copy { src, .. } => Some(*src),
            InstKind::AttrLoad { obj, .. }
            | InstKind::SubscriptLoad {
                obj,
                is_slice: false,
                ..
            } => Some(*obj),
            InstKind::MethodCall { recv, method, .. } if method == "get" => Some(*recv),
            _ => None,
        }
    }

    /// What the instruction `inst` makes of the value it defines, for [`Self::borrowed`]:
    /// whether it is state that outlives the call itself (a global, a variable of an enclosing
    /// function), and whether its object is established to be what the value it reads holds (a
    /// copy of the reference, a plain load) or such state. What a call returns is neither: a
    /// summary states what a function returns only when `MUT112` runs.
    fn outlives_by(&self, inst: &Inst) -> (bool, bool) {
        match &inst.kind {
            InstKind::LoadGlobal { .. } | InstKind::LoadDeref { .. } => (true, true),
            InstKind::Copy { .. } => (false, true),
            InstKind::AttrLoad { obj, attr, .. } => (false, self.plain_read(*obj, attr)),
            InstKind::SubscriptLoad {
                obj,
                is_slice: false,
                ..
            } => (false, self.plain_item(*obj)),
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "get" => (false, args.len() == 1 && self.plain_get(*recv)),
            _ => (false, false),
        }
    }

    /// Whether reading `attr` on the object `obj` holds finds what the instance stores there
    /// (an instance of a project class, or of a pydantic model, by its inferred class: R2).
    fn plain_read(&self, obj: VarId, attr: &str) -> bool {
        attr != "__dict__"
            && self.class_of(obj).is_some_and(|class| {
                self.class_answer(ClassQuestion::Read, class, attr, || {
                    self.cx
                        .decls
                        .attr_read_finds_stored(class, attr, |base| self.catalog_stores(base))
                })
            })
    }

    /// Whether an item load from `obj` reads an item the container holds: a builtin list or
    /// dict whose `__getitem__` no project subclass replaces (R2).
    fn plain_item(&self, obj: VarId) -> bool {
        self.class_of(obj).is_some_and(|class| {
            matches!(class, "builtins.list" | "builtins.dict")
                && self.not_overridden(class, "__getitem__", false)
        })
    }

    /// Whether `obj.get(k)` reads an item a builtin dict holds.
    fn plain_get(&self, obj: VarId) -> bool {
        self.class_of(obj) == Some("builtins.dict")
            && self.not_overridden("builtins.dict", "get", true)
    }

    /// Whether the catalog says the class `base` outside the project stores an attribute on
    /// the instance itself (`stores_on_instance` on its `__setattr__`, R3).
    fn catalog_stores(&self, base: &str) -> bool {
        self.cx
            .kb
            .lookup(&format!("{base}.__setattr__"))
            .is_some_and(|e| e.stores_on_instance)
    }

    /// The first of the copies whose parts the object `v` holds may be (`Step::Below`), or that
    /// `v` may be or be below (`Step::Holder`): through copies, phis, in-place operators, plain or other
    /// loads, element accessors, the steps of iterating a part (not a copy: iterating a copy
    /// is how a container is changed while looping over it), and copies of copies. A load of
    /// a level the copy was given a value of its own, or that a store into the copy
    /// dominating the load rebinds, reads no part of it, and neither does an attribute load
    /// from a builtin container's copy ([`Step::AttrHolder`]). None past the budget.
    fn copies_below(&self, facts: &BelowCopies<'a>, v: VarId, step: Step) -> Option<usize> {
        let shape = &self.ix.shape;
        // A copy of state that may outlive the call is the copy its parts are below; a copy of
        // anything else holds the parts of what it copies.
        let seed = |w: VarId| {
            facts
                .by_dst
                .get(&w)
                .copied()
                .filter(|s| facts.borrowed[*s].0)
        };
        let holds_through = |site: usize, step: Step| match step {
            Step::Below => false,
            Step::Holder => true,
            Step::AttrHolder => facts.sites[site].shares_attributes(),
        };
        let own = |(w, step): (VarId, Step)| Witness(seed(w).filter(|s| holds_through(*s, step)));
        let next = |(w, step): (VarId, Step), out: &mut Vec<(VarId, Step)>| match shape.def(w) {
            Def::Phi(b, i) => out.extend(
                (self.f.block(b).phis[i as usize].incoming.iter())
                    .filter(|(_, x)| *x != w)
                    .map(|(_, x)| (*x, step)),
            ),
            Def::Inst(b, i) => {
                let inst = &self.f.block(b).insts[i as usize];
                if let Some((container, level)) = self.load_of(&inst.kind) {
                    // A holder holds the changed object below the item the load reads.
                    let below = step.holds();
                    let key = self.key_of(&inst.kind);
                    if !self.rebound_before(facts, container, &level, key, (b, i), below) {
                        let step = match level {
                            Level::Attr(_) => Step::AttrHolder,
                            Level::Key(_) => Step::Holder,
                        };
                        out.push((container, step));
                    }
                    return;
                }
                if step.holds() {
                    out.push((w, Step::Below));
                    // A copy of a copy, or of a part of one, holds those parts too.
                    if let Some(&site) = facts.by_dst.get(&w).filter(|_| seed(w).is_none())
                        && holds_through(site, step)
                    {
                        out.push((facts.sites[site].copied, step));
                    }
                }
                match &inst.kind {
                    InstKind::Copy { src, .. } => out.push((*src, step)),
                    InstKind::BinOp {
                        lhs,
                        in_place: true,
                        ..
                    } => out.push((*lhs, step)),
                    _ if step.holds() => {}
                    InstKind::IterNext { iter, .. } => {
                        if let Some(InstKind::MakeIter { iterable, .. }) =
                            shape.inst(*iter).map(|i| &i.kind)
                            && !self.is_copy(facts, *iterable)
                        {
                            out.push((*iterable, Step::Holder));
                        }
                    }
                    _ => {}
                }
            }
            Def::Param | Def::None => {}
        };
        (facts.may.ask(&facts.budget, (v, step), own, next))
            .map(|witness| witness.0)
            .open_means(None)
    }

    /// Whether the value `v` is one of the copies (through copies and phis of it alone).
    fn is_copy(&self, facts: &BelowCopies<'a>, v: VarId) -> bool {
        facts.by_dst.contains_key(&self.ix.shape.copy_root(v))
    }

    /// The container a load reads from, and the level it reads: an item (`c["k"]`, `c[i]`),
    /// an attribute (not `__dict__`, the instance's own storage), or an element accessor
    /// (`c.get("k")`, `c.pop("k")`, `c.setdefault("k", d)`).
    fn load_of(&self, kind: &InstKind) -> Option<(VarId, Level)> {
        let shape = &self.ix.shape;
        match kind {
            InstKind::SubscriptLoad {
                obj,
                key_const,
                is_slice: false,
                ..
            } => Some((*obj, Level::Key(key_const.clone()))),
            InstKind::AttrLoad { obj, attr, .. } if attr != "__dict__" => {
                Some((*obj, Level::Attr(attr.clone())))
            }
            InstKind::MethodCall {
                recv, method, args, ..
            } if matches!(
                method.as_str(),
                "get" | "pop" | "setdefault" | "__getitem__"
            ) =>
            {
                let key = args
                    .first()
                    .and_then(|a| shape.str_const(*a))
                    .map(str::to_owned);
                Some((*recv, Level::Key(key)))
            }
            _ => None,
        }
    }

    /// The key value an item load reads under (`c[k]`, `c.get(k)`), for [`Self::rebound_before`].
    fn key_of(&self, kind: &InstKind) -> Option<VarId> {
        match kind {
            InstKind::SubscriptLoad { index, .. } => Some(*index),
            InstKind::MethodCall { args, .. } => args.first().copied(),
            _ => None,
        }
    }

    /// Whether a store into the copy `container` holds (or a copy of the reference to it)
    /// rebinds `level` on every path to the load at `at`, which reads under the key value `key`
    /// (for a change `below` the item the load reads, when set): a store of that very level
    /// dominates the load. A load of a level the copy call names
    /// (`replace(x, f=v)`, `model_copy(update={"f": v})`) reads none of the copied value's parts
    /// either. Under a key heki cannot read, a store names the load's item only by the same key
    /// value, or at the end of a list the load reads with `c[-1]`, and it gives the item a value
    /// of its own only when it stores a new object the copied value cannot reach and nothing
    /// between it and the load may store another one ([`Self::gives_new_object`]). Below that
    /// object, a change is in a new object only when every object it holds is new too and
    /// nothing between the two writes into it or into an object read from it
    /// ([`Self::below_kills`]).
    fn rebound_before(
        &self,
        facts: &BelowCopies<'a>,
        container: VarId,
        level: &Level,
        key: Option<VarId>,
        at: (BlockId, u32),
        below: bool,
    ) -> bool {
        let shape = &self.ix.shape;
        let root = shape.copy_root(container);
        if let (Some(&site), Level::Attr(attr)) = (facts.by_dst.get(&root), level)
            && facts.sites[site]
                .given
                .as_ref()
                .is_some_and(|given| given.contains(attr))
        {
            return true;
        }
        let stores = self.stores_into(facts, root);
        let dominators = shape.dominators();
        let before = |(b, i): (BlockId, u32)| {
            if b == at.0 {
                i < at.1
            } else {
                dominators.dominates(b, at.0)
            }
        };
        if *level == Level::Key(None) {
            let Some(key) = key else {
                return false;
            };
            let mut same = self
                .read_items(key)
                .into_iter()
                .flatten()
                .filter_map(|item| stores.by_value.get(&item))
                .flatten();
            // One step per store a load is checked against.
            let count = same.clone().count();
            return facts.budget.take(count)
                && same.any(|g| {
                    before(g.at)
                        && self.gives_new_object(&stores, g, at)
                        && (!below || g.new_below && !stores.below.between(g.at, at))
                });
        }
        let Some(same) = stores.by_level.get(level) else {
            return false;
        };
        facts.budget.take(same.len()) && same.iter().any(|&at| before(at))
    }

    /// The items a load under the key value `key` reads: the item under that value, or under that
    /// integer constant, and for `-1` the last item an `append` stores.
    fn read_items(&self, key: VarId) -> [Option<GivenItem>; 2] {
        let key = self.ix.shape.copy_root(key);
        match self.ix.shape.int_const(key) {
            Some(-1) => [Some(GivenItem::Index(-1)), Some(GivenItem::Last)],
            Some(n) => [Some(GivenItem::Index(n)), None],
            None => [Some(GivenItem::Key(key)), None],
        }
    }

    /// Whether the store `given` into the object of `stores`, which dominates the load at `to`,
    /// gives the item the load reads a new object: it stores one the copied value cannot reach,
    /// and no use of the object between them may store another object there or hand the object
    /// to other code ([`Kills`]).
    fn gives_new_object(&self, stores: &Stores, given: &Given, to: (BlockId, u32)) -> bool {
        given.new && !stores.kills.between(given.at, to)
    }

    /// Whether the value `value` is a new object on every path: a copy, or a builtin container
    /// built or copied there ([`fresh::source`]: a display, a comprehension, a builtin
    /// constructor, a catalog copy, a slice).
    fn new_object(&self, facts: &BelowCopies<'a>, value: VarId) -> bool {
        let value = self.ix.shape.copy_root(value);
        facts.by_dst.contains_key(&value) || self.built_here(value).is_some()
    }

    /// Whether the value `value` is a builtin container built there (`Some(true)`: a display, a
    /// comprehension, a builtin constructor) or copied there (`Some(false)`: a catalog copy, a
    /// slice), by [`fresh::source`].
    fn built_here(&self, value: VarId) -> Option<bool> {
        let inst = self.ix.shape.inst(value)?;
        let callee = self.call_of(inst).map(|call| call.callee);
        match fresh::source(
            &inst.kind,
            callee.as_ref(),
            false,
            self.types.get(&value),
            |v| self.class_of(v),
            self.cx.kb,
        )? {
            Source::Built(_) => Some(true),
            Source::Copied(_) => Some(false),
            Source::Calls { .. } => None,
        }
    }

    /// The store at `at` of the value `value` into an item it names by a value.
    fn given(&self, facts: &BelowCopies<'a>, value: VarId, at: (BlockId, u32)) -> Given {
        let new = self.unshared(facts, value, at);
        Given {
            at,
            new,
            new_below: new && self.new_all_the_way(facts, value),
        }
    }

    /// Whether every object the new object `value` holds is new as well, so that a change below
    /// it reaches none of the copied value's parts: a constant, or an object nothing but what
    /// holds it reads (no comprehension, which its loop fills, and nothing filled before it is
    /// stored) that is a display of such objects, a builtin constructor called with no argument,
    /// or a deep copy.
    fn new_all_the_way(&self, facts: &BelowCopies<'a>, value: VarId) -> bool {
        let shape = &self.ix.shape;
        // What a display holds: its elements, the values of its keys and the mappings it unpacks
        // (each through copies of the reference).
        let next = |v: VarId, out: &mut Vec<VarId>| match shape.inst(v).map(|inst| &inst.kind) {
            Some(InstKind::AllocBuiltin { elems, .. }) => {
                out.extend(elems.iter().map(|e| shape.copy_root(*e)));
            }
            Some(InstKind::DictLiteral { entries, .. }) => {
                out.extend(entries.iter().map(|entry| match entry {
                    DictEntry::KeyValue { value, .. } | DictEntry::Unpack { dict: value } => {
                        shape.copy_root(*value)
                    }
                }));
            }
            _ => {}
        };
        let visit = |v: VarId| {
            let uses = self.copy_uses(facts, v);
            let new = match shape.inst(v).map(|inst| (inst, &inst.kind)) {
                Some((_, InstKind::Const { .. })) => return Visit::Prune,
                _ if !uses.complete || uses.uses.len() != 1 => false,
                Some((_, InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. })) => true,
                Some((
                    inst,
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
                )) => {
                    let arguments = args.len() + kwargs.len() + usize::from(star_from.is_some());
                    let deep = self.call_of(inst).is_some_and(|call| {
                        matches!(&call.callee, Callee::External(symbol)
                            if self.cx.kb.lookup(symbol).and_then(|e| e.copy_sanitizer)
                                == Some(CopyDepth::Deep))
                    });
                    // A copy method called with no argument (`x.copy()`) copies its receiver.
                    if deep {
                        arguments == 1
                    } else {
                        arguments == 0 && self.built_here(v) == Some(true)
                    }
                }
                _ => false,
            };
            if new { Visit::Expand } else { Visit::Stop(()) }
        };
        let starts = [shape.copy_root(value)];
        reach(&facts.budget, starts, next, visit)
            .open_means(Some(()))
            .is_none()
    }

    /// Whether the store at `at` of the value `value` gives the item a new object the copied
    /// value cannot reach: a new object ([`Self::new_object`]) that no use before the store
    /// may have stored into the copied value or handed to a call ([`Self::handed`]). Made in the
    /// store's block before it, the object is made anew on every path from a later use back to
    /// the store, so only the uses between the two count. Made elsewhere, every use but the
    /// store counts, as heki does not tell which of them may run first.
    fn unshared(&self, facts: &BelowCopies<'a>, value: VarId, at: (BlockId, u32)) -> bool {
        if !self.new_object(facts, value) {
            return false;
        }
        let root = self.ix.shape.copy_root(value);
        let handed = self.handed(facts, root);
        let in_store_block = handed.in_block.get(&at.0).map_or(&[][..], Vec::as_slice);
        let handed_before = match self.ix.shape.def(root) {
            Def::Inst(b, made) if b == at.0 && made < at.1 => {
                let next = in_store_block.partition_point(|i| *i <= made);
                in_store_block.get(next).is_some_and(|i| *i < at.1)
            }
            _ => handed.count > usize::from(in_store_block.binary_search(&at.1).is_ok()),
        };
        handed.complete && !handed_before
    }

    /// [`Handed`] of the object `root`, from its uses ([`Self::copy_uses`]): an instruction that
    /// may store it, hand it to a call, or put it in another object ([`Self::copy_use_reads`]),
    /// or that makes an object holding it ([`Self::copy_use_retains`]), and a phi, which hands
    /// it on to another value. A terminator only tests it or ends the
    /// function.
    fn handed(&self, facts: &BelowCopies<'a>, root: VarId) -> Rc<Handed> {
        if let Some(handed) = facts.handed.borrow().get(&root) {
            return Rc::clone(handed);
        }
        let uses = self.copy_uses(facts, root);
        let container = (self.builtin_with(facts, root, "__setitem__", false)).is_some();
        let mut handed = Handed {
            complete: uses.complete && facts.budget.take(uses.uses.len()),
            ..Handed::default()
        };
        for (v, u) in &uses.uses {
            let Use::Inst(b, i) = *u else {
                handed.count += usize::from(matches!(u, Use::Phi(..)));
                continue;
            };
            let kind = &self.f.block(b).insts[i as usize].kind;
            if !self.copy_use_reads(kind, *v, container) || self.copy_use_retains(kind, *v) {
                handed.count += 1;
                handed.in_block.entry(b).or_default().push(i);
            }
        }
        for at in handed.in_block.values_mut() {
            at.sort_unstable();
        }
        let handed = Rc::new(handed);
        facts.handed.borrow_mut().insert(root, Rc::clone(&handed));
        handed
    }

    /// [`Kills`] of the objects whose `uses` these are, a value of which is a builtin container
    /// when `container` holds for it: a store or delete into one, a use that may change what it
    /// holds or hand it to other code ([`Self::copy_use_reads`], for which any item use of an
    /// object that is no builtin container may run the project's code), or a phi.
    fn kills(
        &self,
        facts: &BelowCopies<'a>,
        container: impl Fn(VarId) -> bool,
        uses: &CopyUses,
    ) -> Kills {
        let dominators = self.ix.shape.dominators();
        let mut kills = Kills {
            complete: uses.complete && facts.budget.take(uses.uses.len()),
            ..Kills::default()
        };
        for (v, u) in &uses.uses {
            let block = match *u {
                Use::Inst(b, i) => {
                    let kind = &self.f.block(b).insts[i as usize].kind;
                    let stores = matches!(
                        kind,
                        InstKind::SubscriptStore { .. }
                            | InstKind::SubscriptDelete { .. }
                            | InstKind::AttrStore { .. }
                            | InstKind::AttrDelete { .. }
                    );
                    if !stores && self.copy_use_reads(kind, *v, container(*v)) {
                        continue;
                    }
                    kills.in_block.entry(b).or_default().push(i);
                    b
                }
                Use::Phi(b, _) => b,
                Use::Terminator(_) => continue,
            };
            // One step per block marked: each is marked once.
            let mut above = dominators.strict_dominator(block);
            while let Some(d) = above
                && kills.above.insert(d)
            {
                kills.complete &= facts.budget.take(1);
                above = dominators.strict_dominator(d);
            }
        }
        for at in kills.in_block.values_mut() {
            at.sort_unstable();
        }
        kills
    }

    /// The builtin container the object `root` is, when no project subclass replaces its
    /// `method` (R2): what a container copy makes, or its inferred class (or the copied value's).
    fn builtin_with(
        &self,
        facts: &BelowCopies<'a>,
        root: VarId,
        method: &str,
        by_name: bool,
    ) -> Option<ContainerKind> {
        let site = facts.by_dst.get(&root).map(|s| &facts.sites[*s]);
        if let Some(CopyKind::Container {
            made: Some(made), ..
        }) = site.map(|s| s.kind)
        {
            return Some(made);
        }
        let class = (self.class_of(root)).or_else(|| site.and_then(|s| self.class_of(s.copied)))?;
        let kind = ContainerKind::ALL
            .into_iter()
            .find(|k| k.class() == class)?;
        self.not_overridden(class, method, by_name).then_some(kind)
    }

    /// The stores into the object `root` holds (through copies of the reference to it), by
    /// level and block, with their indexes in the block: item stores and deletes, attribute
    /// stores and deletes. The store of an augmented assignment (`c["k"] += [x]`) puts back the
    /// object an in-place operator returned of what the level held: a builtin container's
    /// operator returns the container itself, so it rebinds nothing.
    fn stores_into(&self, facts: &BelowCopies<'a>, root: VarId) -> Rc<Stores> {
        if let Some(stores) = facts.stores.borrow().get(&root) {
            return Rc::clone(stores);
        }
        let shape = &self.ix.shape;
        let mut stores = Stores::default();
        let uses = self.copy_uses(facts, root);
        for (_, u) in &uses.uses {
            let Use::Inst(b, i) = *u else { continue };
            let kind = &self.f.block(b).insts[i as usize].kind;
            if let Some(call) = CallInst::of(kind)
                && let Some((recv, method)) = call.recv
                && shape.copy_root(recv) == root
            {
                self.method_stores(facts, root, method, &call, (b, i), &mut stores);
                continue;
            }
            let (obj, level, value) = match kind {
                InstKind::SubscriptStore {
                    obj,
                    key_const: None,
                    index,
                    value,
                    ..
                } if shape.copy_root(*obj) == root => {
                    let index = shape.copy_root(*index);
                    let item = shape
                        .int_const(index)
                        .map_or(GivenItem::Key(index), GivenItem::Index);
                    let given = self.given(facts, *value, (b, i));
                    stores.by_value.entry(item).or_default().push(given);
                    (*obj, Level::Key(None), Some(*value))
                }
                InstKind::SubscriptStore {
                    obj,
                    key_const,
                    value,
                    ..
                } => (*obj, Level::Key(key_const.clone()), Some(*value)),
                InstKind::SubscriptDelete { obj, key_const, .. } => {
                    (*obj, Level::Key(key_const.clone()), None)
                }
                InstKind::AttrStore { obj, attr, value } => {
                    (*obj, Level::Attr(attr.clone()), Some(*value))
                }
                InstKind::AttrDelete { obj, attr } => (*obj, Level::Attr(attr.clone()), None),
                _ => continue,
            };
            let into_root = self.ix.shape.copy_root(obj) == root;
            if into_root && !value.is_some_and(|v| self.stores_back(root, &level, v)) {
                stores.items |= matches!(level, Level::Key(_));
                stores.by_level.entry(level).or_default().push((b, i));
            }
        }
        if !stores.by_value.is_empty() {
            let container = (self.builtin_with(facts, root, "__setitem__", false)).is_some();
            stores.kills = self.kills(facts, |_| container, &uses);
            stores.below = self.below_kills(facts, root);
        }
        let stores = Rc::new(stores);
        facts.stores.borrow_mut().insert(root, Rc::clone(&stores));
        stores
    }

    /// [`Kills`] of the objects the object `root` holds, at any depth: the uses of each value
    /// read from `root` (an item or attribute load, an iteration, a method or builtin that reads
    /// it), and of each value read from one of those, that may write into it or hand it to other
    /// code. A value counts as a builtin container only when heki knows it is one, so any item
    /// use of another may run the project's code. A new object stored into `root` holds what it
    /// held at the store until one of these runs: one may put an object of the copied value below
    /// it (`copied[key]["rows"].append(plan[key]["rows"][0])`).
    fn below_kills(&self, facts: &BelowCopies<'a>, root: VarId) -> Kills {
        let shape = &self.ix.shape;
        let container = |v: VarId| {
            (self.builtin_with(facts, shape.copy_root(v), "__setitem__", false)).is_some()
        };
        let next = |v: VarId, out: &mut Vec<VarId>| {
            for (used, u) in &self.copy_uses(facts, v).uses {
                let Use::Inst(b, i) = *u else { continue };
                let kind = &self.f.block(b).insts[i as usize].kind;
                if self.copy_use_reads(kind, *used, container(*used))
                    && let Some(dst) = kind.dst()
                {
                    out.push(shape.copy_root(dst));
                }
            }
        };
        let mut below = CopyUses {
            uses: Vec::new(),
            complete: true,
        };
        let visit = |v: VarId| {
            if v != root {
                let uses = self.copy_uses(facts, v);
                below.uses.extend(uses.uses.iter().copied());
                below.complete &= uses.complete;
            }
            Visit::<()>::Expand
        };
        // Past the budget an object below may be read by a use the walk did not see.
        let open = reach(&facts.budget, [root], next, visit).is_open();
        below.complete &= !open;
        self.kills(facts, container, &below)
    }

    /// The items the call `call` of the method `method` of the builtin container `root` stores,
    /// into `stores`: `update` on a dict stores each keyword and each constant key of a dict
    /// display it is handed (any key for other arguments), and `append` on a list stores its
    /// last item.
    fn method_stores(
        &self,
        facts: &BelowCopies<'a>,
        root: VarId,
        method: &str,
        call: &CallInst<'_>,
        at: (BlockId, u32),
        stores: &mut Stores,
    ) {
        match (method, call.args) {
            ("update", _)
                if self.builtin_with(facts, root, "update", true) == Some(ContainerKind::Dict) =>
            {
                let shape = &self.ix.shape;
                let mut keys: Vec<Option<String>> =
                    call.kwargs.iter().map(|(name, _)| name.clone()).collect();
                for arg in call.args {
                    match shape.inst(*arg).map(|i| &i.kind) {
                        Some(InstKind::DictLiteral { entries, .. }) => {
                            keys.extend(entries.iter().map(|entry| match entry {
                                DictEntry::KeyValue { key, .. } => {
                                    shape.str_const(*key).map(str::to_owned)
                                }
                                DictEntry::Unpack { .. } => None,
                            }));
                        }
                        _ => keys.push(None),
                    }
                }
                stores.items |= !keys.is_empty();
                for key in keys {
                    stores.by_level.entry(Level::Key(key)).or_default().push(at);
                }
            }
            ("append", [value])
                if self.builtin_with(facts, root, "append", true) == Some(ContainerKind::List) =>
            {
                stores.items = true;
                let given = self.given(facts, *value, at);
                stores
                    .by_value
                    .entry(GivenItem::Last)
                    .or_default()
                    .push(given);
            }
            _ => {}
        }
    }

    /// Whether storing `value` into `level` of `root` puts back the result of an in-place
    /// operator on a builtin container loaded from that level of `root`.
    fn stores_back(&self, root: VarId, level: &Level, value: VarId) -> bool {
        let shape = &self.ix.shape;
        let Some(InstKind::BinOp {
            lhs,
            in_place: true,
            ..
        }) = shape.inst(value).map(|i| &i.kind)
        else {
            return false;
        };
        let loaded = shape.inst(*lhs).and_then(|i| self.load_of(&i.kind));
        let builtin = self
            .class_of(*lhs)
            .is_some_and(|t| mutable_builtin(self.cx.decls, t));
        builtin
            && *level != Level::Key(None)
            && loaded.is_some_and(|(obj, loaded)| shape.copy_root(obj) == root && loaded == *level)
    }

    /// The uses of `root` and of the copies of the reference to it, each with the value it
    /// uses.
    fn copy_uses(&self, facts: &BelowCopies<'a>, root: VarId) -> Rc<CopyUses> {
        if let Some(uses) = facts.uses.borrow().get(&root) {
            return Rc::clone(uses);
        }
        let shape = &self.ix.shape;
        let mut uses = Vec::new();
        let next = |v: VarId, out: &mut Vec<VarId>| {
            for u in shape.readers(v) {
                if let Use::Inst(b, i) = *u
                    && let InstKind::Copy { dst, .. } = &self.f.block(b).insts[i as usize].kind
                {
                    out.push(*dst);
                }
            }
        };
        let visit = |v: VarId| {
            uses.extend(shape.readers(v).iter().map(|u| (v, *u)));
            Visit::<()>::Expand
        };
        // Past the budget the uses are incomplete: an unknown use keeps the claim open.
        let complete = !reach(&facts.budget, [root], next, visit).is_open();
        let uses = Rc::new(CopyUses { uses, complete });
        facts.uses.borrow_mut().insert(root, Rc::clone(&uses));
        uses
    }

    /// The change `inst` makes below one of the copies, if any: the copy site, the value `inst`
    /// changes itself (`None`: a helper it calls makes the change), and the call to that helper.
    fn below_change(
        &self,
        facts: &BelowCopies<'a>,
        inst: &'a Inst,
    ) -> Option<(usize, Option<VarId>, Vec<CallHop>)> {
        let changed = match &inst.kind {
            InstKind::AttrStore { obj, .. }
            | InstKind::AttrDelete { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => Some(*obj),
            InstKind::MethodCall { recv, method, .. } if heki_effect::container_mutator(method) => {
                Some(*recv)
            }
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } => Some(*lhs).filter(|lhs| {
                self.class_of(*lhs)
                    .is_some_and(|t| mutable_builtin(self.cx.decls, t))
            }),
            _ => None,
        };
        if let Some(v) = changed {
            let sites = self.copies_below(facts, v, Step::Below);
            return sites.map(|s| (s, changed, Vec::new()));
        }
        // Handing a part of a copy to a helper that changes that parameter, or the copy
        // itself to one that changes what its parameter holds.
        let shape = &self.ix.shape;
        let call = site_call(&|v| shape.inst(v), self.sites, inst, false)?;
        for (key, _, pos, var) in call.bound_arguments(self.cx) {
            let p = u8::try_from(pos).ok().filter(|p| *p < 64)?;
            let facts_run = self.facts_run_by_call(inst.span, key);
            let below = self.copies_below(facts, var, Step::Below);
            let changes_part = facts_run.iter().any(|f| f.changes_param_state(p, None));
            let site = below.filter(|_| changes_part).or_else(|| {
                // What a builtin container's copy shares is its items, never an attribute.
                let changes_below = |copy: &CopySite<'_>| {
                    facts_run.iter().any(|f| {
                        f.changed_param_attrs.get(&p).is_some_and(|attrs| {
                            let shared: BTreeSet<String> = (attrs.iter())
                                .filter(|a| {
                                    copy.shares_attributes()
                                        || a.as_str() == heki_effect::ELEMENTS_PATH
                                })
                                .cloned()
                                .collect();
                            f.changes_param_state(p, Some(&shared))
                        })
                    })
                };
                let copy = facts.by_dst.get(&shape.copy_root(var)).copied();
                copy.filter(|s| facts.borrowed[*s].0 && changes_below(&facts.sites[*s]))
            });
            if let Some(site) = site {
                let hop = CallHop {
                    caller: self.key.clone(),
                    callee: key.fqn(),
                    span: inst.span,
                    path: self.unit.input.path.clone(),
                };
                return Some((site, None, vec![hop]));
            }
        }
        None
    }

    /// The writes of attributes of objects below the copies that fill a memo or initialize it
    /// lazily, which leave what the object computes as it was (as for `MUT202`).
    fn below_memo_fills(&self, facts: &BelowCopies<'a>) -> FxHashSet<(BlockId, u32)> {
        let objects: FxHashMap<VarId, u32> = (self.f.blocks.iter())
            .flat_map(|b| &b.insts)
            .filter_map(|inst| inst.kind.dst())
            .filter(|v| self.copies_below(facts, *v, Step::Below).is_some())
            .map(|v| (v, self.ix.shape.copy_root(v).0))
            .collect();
        if objects.is_empty() {
            return FxHashSet::default();
        }
        attr_writes(&self.ix.shape, &objects)
            .into_iter()
            .filter(|(attr, w)| w.fills_memo(attr) || w.lazy_init)
            .map(|(_, w)| (w.block, w.index))
            .collect()
    }

    fn report_below(
        &self,
        out: &mut Vec<Diagnostic>,
        facts: &BelowCopies<'a>,
        inst: &'a Inst,
        site: usize,
        changed: Option<VarId>,
        chain: Vec<CallHop>,
    ) {
        let copy = &facts.sites[site];
        let exact = changed.is_some_and(|v| self.exact_below_copy(facts, inst, v, site));
        let line = self.unit.lines.line_col(copy.inst.span.start).0;
        let original = self.value_text(copy.copied);
        let shares = if exact { "shares" } else { "may share" };
        let message = format!(
            "`{}` changes in place an object that its shallow copy of {original} ({}, line {line}) {shares} with {original}",
            self.key.qualname, copy.text,
        );
        let mut related = vec![CallHop {
            caller: self.key.clone(),
            callee: copy.text.trim_matches('`').to_owned(),
            span: copy.inst.span,
            path: self.unit.input.path.clone(),
        }];
        related.extend(chain);
        let target = self
            .f
            .var_name(copy.dst)
            .map_or_else(|| original.trim_matches('`').to_owned(), str::to_owned);
        let tier = if exact {
            heki_diagnostics::Certainty::Exact
        } else {
            heki_diagnostics::Certainty::Heuristic
        };
        // `below_copies` runs only where the rule is enabled.
        if let Some(d) = self.cx.emit(
            out,
            "MUT115",
            self.unit,
            inst.span,
            &self.key.qualname,
            target,
            message,
            Some("copy the nested object too before changing it (`copy.deepcopy(...)`, or a copy of that part)".to_owned()),
            &related,
        ) {
            d.certainty = tier.at_most(d.certainty);
        }
    }

    /// Whether the change `inst` makes below the copy `site` states `MUT115`'s exact claim:
    /// every premise of the rule page holds.
    fn exact_below_copy(
        &self,
        facts: &BelowCopies<'a>,
        inst: &Inst,
        changed: VarId,
        site: usize,
    ) -> bool {
        self.copies_shallowly(&facts.sites[site])
            && facts.borrowed[site].1
            && matches!(
                self.held(facts, changed),
                Some(Held::Below { site: held, first })
                    if held == site && self.still_shared(facts, site, first)
            )
            && self.changes_in_place(&inst.kind, changed)
    }

    /// Shallow copy: the copy shares what is below its top level with the copied value, by
    /// its class (R2) and the methods the copy runs.
    fn copies_shallowly(&self, copy: &CopySite<'_>) -> bool {
        let decls = self.cx.decls;
        let Some(class) = self.class_of(copy.copied).filter(|_| copy.keywords_known) else {
            return false;
        };
        match copy.kind {
            CopyKind::Container { reads, by_name, .. } => {
                BUILTIN_COPIED.contains(&class)
                    && reads.iter().all(|m| self.not_overridden(class, m, by_name))
            }
            CopyKind::CopyCopy => {
                decls.is_project_class(class)
                    && self.class_answer(ClassQuestion::CopyHooks, class, "", || {
                        decls.binds_none_of(class, COPY_HOOKS, |_| false)
                    })
            }
            CopyKind::ModelCopy => {
                decls.is_project_class(class)
                    && self.class_answer(ClassQuestion::ModelCopyHooks, class, "", || {
                        decls.binds_none_of(class, &["__copy__", "model_copy"], |base| {
                            base == "pydantic.BaseModel"
                        })
                    })
            }
            CopyKind::Other => false,
        }
    }

    /// What the value `v` holds on every path to its use, of the copies
    /// ([`Self::held_facts`]).
    fn held(&self, facts: &BelowCopies<'a>, v: VarId) -> Option<Held> {
        let held = facts.held.get_or_init(|| self.held_facts(facts));
        match held.get(&v) {
            Some(MustHeld::Known(h)) => Some(*h),
            _ => None,
        }
    }

    /// What each value holds on every path, of the copies: a copy (through copies of the
    /// reference and phis whose inputs agree), or an object one holds, read by a plain load (an
    /// item of a builtin list or dict, a plain attribute of an instance) of a level the copy was
    /// not given a value of its own for, nor rebound before. An optimistic must-question over
    /// the function's values ([`fixpoint`]): a value starts with no fact and only loses one.
    /// Past the budget no value holds anything.
    fn held_facts(&self, facts: &BelowCopies<'a>) -> FxHashMap<VarId, MustHeld> {
        let shape = &self.ix.shape;
        let f = self.f;
        let vars: Vec<VarId> = (f.params.iter().map(|p| p.var))
            .chain(f.blocks.iter().flat_map(|b| {
                (b.phis.iter().map(|p| p.dst)).chain(b.insts.iter().filter_map(|i| i.kind.dst()))
            }))
            .collect();
        let index: FxHashMap<VarId, usize> =
            vars.iter().enumerate().map(|(i, v)| (*v, i)).collect();
        let readers = |i: usize, out: &mut Vec<usize>| {
            for u in shape.readers(vars[i]) {
                let dst = match *u {
                    Use::Inst(b, k) => f.block(b).insts[k as usize].kind.dst(),
                    Use::Phi(b, k) => Some(f.block(b).phis[k as usize].dst),
                    Use::Terminator(_) => None,
                };
                out.extend(dst.and_then(|d| index.get(&d).copied()));
            }
        };
        let spec = Sparse {
            nodes: vars.len(),
            readers: &readers,
            max_visits: 4,
        };
        let transfer = |i: usize, known: &Facts<MustHeld>| -> Option<MustHeld> {
            let v = vars[i];
            let of = |w: VarId| index.get(&w).and_then(|j| known.get(*j)).cloned();
            if let Some(&site) = facts.by_dst.get(&v) {
                return Some(MustHeld::Known(Held::Copy(site)));
            }
            match shape.def(v) {
                Def::Phi(b, k) => {
                    let phi = &f.block(b).phis[k as usize];
                    let mut joined: Option<MustHeld> = None;
                    for (_, input) in phi.incoming.iter().filter(|(_, x)| *x != v) {
                        if let Some(fact) = of(*input) {
                            match &mut joined {
                                Some(j) => {
                                    j.join(&fact);
                                }
                                None => joined = Some(fact),
                            }
                        }
                    }
                    joined
                }
                Def::Inst(b, k) => {
                    let kind = &f.block(b).insts[k as usize].kind;
                    if let InstKind::Copy { src, .. } = kind {
                        return of(*src);
                    }
                    let held = self.loaded_held(facts, kind, v, (b, k), of);
                    Some(held.unwrap_or(MustHeld::Conflict))
                }
                // A parameter holds no copy of the function's.
                Def::Param | Def::None => Some(MustHeld::Conflict),
            }
        };
        let found = fixpoint(&facts.budget, spec, transfer).map(|found| {
            (found.into_vec().into_iter().enumerate())
                .filter_map(|(i, fact)| Some((vars[i], fact?)))
                .collect()
        });
        found.open_means(FxHashMap::default())
    }

    /// What the load `kind` (defining `v` at `at`) holds of the copies, given what the
    /// container it reads holds (`of`): `None` when it is no plain load of a copy or of an
    /// object below one, or not yet known.
    fn loaded_held(
        &self,
        facts: &BelowCopies<'a>,
        kind: &InstKind,
        v: VarId,
        at: (BlockId, u32),
        of: impl Fn(VarId) -> Option<MustHeld>,
    ) -> Option<MustHeld> {
        let (container, level) = self.load_of(kind)?;
        // `pop` and `setdefault` may change what the container holds.
        if let InstKind::MethodCall { method, args, .. } = kind
            && (method != "get" || args.len() != 1)
        {
            return None;
        }
        if self.rebound_before(facts, container, &level, self.key_of(kind), at, false) {
            return None;
        }
        // An object below one the copy holds lives in an object the copied value shares, so
        // any code reaching that object may have replaced it since the copy was made.
        Some(match of(container)? {
            MustHeld::Known(Held::Copy(site))
                if self.first_load_plain(&facts.sites[site], container, &level) =>
            {
                MustHeld::Known(Held::Below { site, first: v })
            }
            _ => MustHeld::Conflict,
        })
    }

    /// Whether the first load from the copy, of `level`, reads what the copy holds there: an
    /// item of a builtin list or dict copy, or a plain attribute of an instance copy.
    fn first_load_plain(&self, copy: &CopySite<'_>, container: VarId, level: &Level) -> bool {
        match (copy.kind, level) {
            (CopyKind::Container { made, .. }, Level::Key(_)) => {
                // `x.copy()` makes the builtin `x` is.
                let made = made.or_else(|| {
                    (ContainerKind::ALL.into_iter())
                        .find(|k| Some(k.class()) == self.class_of(copy.copied))
                });
                matches!(made, Some(ContainerKind::Dict | ContainerKind::List))
            }
            (CopyKind::CopyCopy | CopyKind::ModelCopy, Level::Attr(attr)) => {
                self.class_of(copy.copied).is_some_and(|class| {
                    self.class_answer(ClassQuestion::Read, class, attr, || {
                        self.cx
                            .decls
                            .attr_read_finds_stored(class, attr, |base| self.catalog_stores(base))
                    })
                }) && self
                    .class_of(container)
                    .is_none_or(|c| Some(c) == self.class_of(copy.copied))
            }
            _ => false,
        }
    }

    /// Still shared: nothing gives the copy's `level` (the one its load `first` reads) a
    /// value of its own anywhere in the function. No store or delete of that level into the
    /// copy, no `update=` or keyword of the copy call naming it, no method changing a copied
    /// container's items, and the copy reaches no other code: its uses are plain loads,
    /// methods and builtins that only read it, iterations, and returns.
    fn still_shared(&self, facts: &BelowCopies<'a>, site: usize, first: VarId) -> bool {
        let level = (self.ix.shape.inst(first)).and_then(|load| self.load_of(&load.kind));
        level.is_some_and(|(_, level)| self.level_kept(facts, site, &level))
    }

    /// [`Self::still_shared`] of the copy `site`'s `level`.
    fn level_kept(&self, facts: &BelowCopies<'a>, site: usize, level: &Level) -> bool {
        let copy = &facts.sites[site];
        let given = match level {
            Level::Attr(attr) => copy.given.as_ref().is_none_or(|g| g.contains(attr)),
            Level::Key(_) => false,
        };
        let stores = self.stores_into(facts, copy.dst);
        // A store under a key heki cannot read may store any; a load under one may read any.
        let replaced = stores.by_level.contains_key(level)
            || match level {
                Level::Key(None) => stores.items,
                Level::Key(Some(_)) => stores.by_level.contains_key(&Level::Key(None)),
                Level::Attr(_) => false,
            };
        let uses = self.copy_uses(facts, copy.dst);
        let container = matches!(copy.kind, CopyKind::Container { .. });
        !given
            && !replaced
            && uses.complete
            && uses.uses.iter().all(|(v, u)| match *u {
                Use::Inst(b, i) => {
                    self.copy_use_reads(&self.f.block(b).insts[i as usize].kind, *v, container)
                }
                Use::Terminator(b) => {
                    let terminator = &self.f.block(b).terminator;
                    matches!(terminator, Terminator::Return(_))
                        || container && matches!(terminator, Terminator::Branch { .. })
                }
                Use::Phi(..) => false,
            })
    }

    /// Whether the instruction `kind`, a use of the copy `v`, rebinds nothing the copy holds
    /// beyond the stores [`Self::stores_into`] lists, and hands the copy to no other code.
    fn copy_use_reads(&self, kind: &InstKind, v: VarId, container: bool) -> bool {
        match kind {
            InstKind::Copy { .. } => true,
            InstKind::AttrLoad { obj, attr, .. } => {
                *obj == v && attr != "__dict__" && (container || self.plain_read(v, attr))
            }
            InstKind::AttrStore { obj, value, .. } => *obj == v && *value != v,
            InstKind::AttrDelete { obj, .. } => *obj == v,
            // The iteration that made the iterator was a use of its own.
            InstKind::IterNext { iter, .. } => *iter == v,
            // An instance's operators, iteration, items, and formatting may run the project's
            // code.
            _ if !container => false,
            InstKind::MakeIter { .. }
            | InstKind::Format { .. }
            | InstKind::BuildString { .. }
            | InstKind::Compare { .. }
            | InstKind::UnaryOp { .. } => true,
            _ if kind.comprehension_operands().is_some() => kind.only_iterates(v),
            InstKind::SubscriptLoad { obj, .. } => *obj == v,
            InstKind::SubscriptStore {
                obj, value, index, ..
            } => *obj == v && *value != v && *index != v,
            InstKind::SubscriptDelete { obj, index, .. } => *obj == v && *index != v,
            InstKind::BinOp { in_place, lhs, .. } => !(*in_place && *lhs == v),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                let handed = args.contains(&v) || kwargs.iter().any(|(_, a)| *a == v);
                *recv == v && !handed && READING_METHODS.contains(&method.as_str())
            }
            InstKind::Call {
                callee_var, kwargs, ..
            } => {
                kwargs.iter().all(|(name, a)| *a != v || name.is_some())
                    && matches!(
                        self.tcx.resolve_call(callee_var.and_then(|c| self.types.get(&c))),
                        Callee::External(s) if READING_BUILTINS.contains(&s.as_str())
                    )
            }
            _ => false,
        }
    }

    /// Whether the instruction `kind`, a use of `v`, makes an object that holds `v` or what `v`
    /// holds: a call of a builtin the catalog gives a shallow copy (`dict`, `list`, `tuple`,
    /// `set`, `frozenset`) keeps the arguments it is given, passed by position, by name or
    /// unpacked, and their items. A deep copy keeps neither.
    fn copy_use_retains(&self, kind: &InstKind, v: VarId) -> bool {
        let InstKind::Call {
            callee_var,
            args,
            kwargs,
            ..
        } = kind
        else {
            return false;
        };
        (args.contains(&v) || kwargs.iter().any(|(_, a)| *a == v))
            && matches!(
                self.tcx.resolve_call(callee_var.and_then(|c| self.types.get(&c))),
                Callee::External(s)
                    if self.cx.kb.lookup(&s).and_then(|e| e.copy_sanitizer)
                        == Some(CopyDepth::Shallow)
            )
    }

    /// Changed below the copy: the instruction `kind` changes the object `changed` holds in
    /// place: an item store or delete, a changing method, or an in-place operator on a builtin
    /// list, dict, or set that no project subclass replaces (R2), or a plain attribute store or
    /// delete on an instance of a project class ([`heki_effect::ProjectDecls::attr_store_on_instance`]).
    fn changes_in_place(&self, kind: &InstKind, changed: VarId) -> bool {
        let decls = self.cx.decls;
        let Some(class) = self.class_of(changed) else {
            return false;
        };
        let container = ContainerKind::ALL.into_iter().find(|k| k.class() == class);
        match (kind, container) {
            (InstKind::SubscriptStore { .. }, Some(k)) => {
                k.takes_item_stores() && self.not_overridden(class, "__setitem__", false)
            }
            (InstKind::SubscriptDelete { .. }, Some(k)) => {
                k.takes_item_stores() && self.not_overridden(class, "__delitem__", false)
            }
            (InstKind::MethodCall { method, .. }, Some(k)) => {
                k.mutator(method) && self.not_overridden(class, method, true)
            }
            (InstKind::BinOp { op, .. }, Some(k)) => {
                k.in_place_op(*op) && self.not_overridden(class, op.in_place_method(), false)
            }
            (InstKind::AttrStore { attr, .. } | InstKind::AttrDelete { attr, .. }, None) => {
                decls.is_project_class(class)
                    && self.class_answer(ClassQuestion::Store, class, attr, || {
                        decls.attr_store_on_instance(class, attr, |base| self.catalog_stores(base))
                    })
            }
            _ => false,
        }
    }

    /// How a message names the value `v`: a parameter or a variable by its name, an attribute
    /// of one (`self.options`), a global by its name.
    fn value_text(&self, v: VarId) -> String {
        let shape = &self.ix.shape;
        let mut parts = Vec::new();
        let mut at = v;
        for _ in 0..4 {
            match shape.inst(at).map(|i| &i.kind) {
                Some(InstKind::AttrLoad { obj, attr, .. }) => {
                    parts.push(attr.clone());
                    at = *obj;
                }
                Some(InstKind::Copy { src, .. }) => at = *src,
                Some(InstKind::LoadGlobal { name, .. } | InstKind::LoadDeref { name, .. }) => {
                    parts.push(name.clone());
                    break;
                }
                _ => {
                    match self.f.var_name(at) {
                        Some(name) => parts.push(name.to_owned()),
                        None => return "the copied value".to_owned(),
                    }
                    break;
                }
            }
        }
        parts.reverse();
        format!("`{}`", parts.join("."))
    }
}

/// The builtin containers whose copies read the items they hold.
const BUILTIN_COPIED: &[&str] = &[
    "builtins.dict",
    "builtins.list",
    "builtins.set",
    "builtins.tuple",
];

/// The members by which a class decides what `copy.copy` of its instances makes.
const COPY_HOOKS: &[&str] = &[
    "__copy__",
    "__reduce__",
    "__reduce_ex__",
    "__getstate__",
    "__setstate__",
];
