//! `MUT115` (`shallow-copy-nested-mutation`): an in-place change of an object below a shallow
//! copy the function made of state that outlives the call. The copy holds the same object as
//! the copied value, so the change is seen through the original too.
//!
//! The copies and what they share are `heki_effect::readonly`'s, the table `MUT202` reads
//! ([`readonly::call_derivation`], [`readonly::display_copies`], [`readonly::subscript_step`]);
//! [`Mut202Fn`] holds the function's values and calls. A report is exact when every premise of
//! the rule page holds ([`Mut202Fn::exact_below_copy`]), heuristic otherwise.

use super::{CallParts, Mut202Fn, attr_writes, mutable_builtin, site_call};
use crate::CallHop;
use heki_ast::text;
use heki_diagnostics::{Diagnostic, RelatedLocation};
use heki_effect::readonly::{self, ContainerKind, Derivation, ReturnStep};
use heki_effect::{Callee, FuncKey, Val};
use heki_ir::BinOpKind;
use heki_ir::walk::{Budget, Closure, Def, Facts, Join, Sparse, Use, Visit, fixpoint, reach};
use heki_ir::{BlockId, DictEntry, Inst, InstKind, Terminator, VarId};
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
    "builtins.frozendict",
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

/// How a report names the way a copy is made: a call it makes (`` `dict(...)` ``,
/// `` `._replace()` ``), or syntax that calls nothing (a slice, `{**...}`, a comprehension).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CopyForm {
    /// The call, as the message writes it.
    Call(String),
    /// The syntax, as the message writes it.
    Syntax(&'static str),
}

impl CopyForm {
    /// How the message names the copy.
    fn text(&self) -> String {
        match self {
            Self::Call(call) => format!("`{call}`"),
            Self::Syntax(syntax) => (*syntax).to_owned(),
        }
    }

    /// The message of the related location at the copy, which the function `maker` makes of
    /// `original`.
    fn related(&self, maker: &str, original: &str) -> String {
        match self {
            Self::Call(call) => format!("`{maker}` calls `{call}`"),
            Self::Syntax(syntax) => format!("`{maker}` copies {original} with {syntax}"),
        }
    }
}

/// A shallow copy `__init__` stores on `self` (`self.rows = list(rows)`) of state that outlives
/// the call, as the other methods of its class read it ([`InitCopies`]).
pub(super) struct InitCopy {
    /// The `__init__` making the copy.
    maker: FuncKey,
    span: heki_ast::Span,
    form: CopyForm,
    /// How the message names the copied value.
    original: String,
    attr: String,
    /// [`CopySite::given`] of the copy.
    given: Option<BTreeSet<String>>,
    /// [`CopySite::shares_attributes`] of the copy: an instance's, not a builtin container's.
    shares_attributes: bool,
}

/// `(class qualname, attribute) -> copy` of the module's classes: the shallow copies their
/// `__init__` stores on `self`.
pub(super) type InitCopies = FxHashMap<(String, String), InitCopy>;

/// A shallow copy the function makes of the value `copied`.
struct CopySite<'a> {
    inst: &'a Inst,
    dst: VarId,
    copied: VarId,
    kind: CopyKind,
    /// How the message names it.
    form: CopyForm,
    /// The attributes (the keys, for a builtin container's copy) the copy is given values of
    /// its own when it is made (`replace(x, f=v)`, `model_copy(update={"f": v})`,
    /// `x | {"k": v}`); `None` when heki cannot read their names (`**kw`, an `update` mapping
    /// that is no dict display with constant keys).
    given: Option<BTreeSet<String>>,
    /// Every keyword of the call is one heki reads (a `deep=` it cannot evaluate may copy
    /// deeply).
    keywords_known: bool,
    /// The copy `__init__` stored on `self` that this load of the attribute reads, made in
    /// another function: the load stands for the copy.
    init: Option<&'a InitCopy>,
}

impl CopySite<'_> {
    /// Whether the copy may share what the copied value holds at an attribute
    /// ([`Step::AttrHolder`]).
    fn shares_attributes(&self) -> bool {
        (self.init).map_or(!matches!(self.kind, CopyKind::Container { .. }), |init| {
            init.shares_attributes
        })
    }

    /// Whether the copy is given a value of its own at `level` when it is made: an attribute
    /// of an instance's copy, a key of a builtin container's copy (any key, for a load under
    /// one heki cannot read, once some key is given).
    fn gives(&self, level: &Level) -> bool {
        let Some(given) = &self.given else {
            return matches!(level, Level::Attr(_));
        };
        match (level, self.shares_attributes()) {
            (Level::Attr(attr), true) => given.contains(attr),
            (Level::Key(Some(key)), false) => given.contains(key),
            (Level::Key(None), false) => !given.is_empty(),
            _ => false,
        }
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

/// An element a comprehension stores ([`Mut202Fn::element_of`]): of the value `copied`, read
/// through the methods `reads` (looked up `by_name`), yielded by the loop whose header is
/// `header`, and held by `copied` at the key `key` names.
struct Element {
    copied: VarId,
    reads: &'static [&'static str],
    by_name: bool,
    header: BlockId,
    key: SourceKey,
}

/// The key a value holds the element of a comprehension at, as the comprehension reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKey {
    /// None the comprehension reads (an element of a list or set, a dict's value).
    None,
    /// The key of the item (`k` of `for k, v in x.items()`), the iteration's element value.
    ItemKey(VarId),
    /// The key iterated (`k` of `x[k] for k in x`).
    Iterated(VarId),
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
    /// The stores of comprehensions that fill their copies (`acc.append(v)`): they make the
    /// copy, so they neither rebind what it holds nor hand it to other code.
    fills: FxHashSet<(BlockId, u32)>,
    budget: Budget,
}

/// The uses of a copy root and of the copies of the reference to it, each with the value it
/// uses; `complete` unless the walk ran past the budget.
struct CopyUses {
    uses: Vec<(VarId, Use)>,
    complete: bool,
}

/// The stores into one object, by level: each one's block and index in the block; and whether
/// one stores an item (under any key).
#[derive(Default)]
struct Stores {
    by_level: FxHashMap<Level, Vec<(BlockId, u32)>>,
    items: bool,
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
            self.cx
                .decls
                .method_not_overridden(class, method, by_name, self.cx.kb)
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
                if let Some((site, changed, helper)) = self.below_change(&facts, inst, at) {
                    reported.insert(inst.span);
                    self.report_below(out, &facts, inst, site, changed, helper);
                }
            }
        }
    }

    /// The copy facts of the function: its shallow copies of values that may outlive the call.
    fn copy_facts(&self) -> BelowCopies<'a> {
        let mut sites = Vec::new();
        let mut fills = FxHashSet::default();
        let rebound = OnceCell::new();
        for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
            if let Some((site, filled_by)) = self.comprehension_copy(inst) {
                sites.push(site);
                fills.extend(filled_by);
            } else if let Some(site) = self
                .copy_site(inst)
                .or_else(|| self.init_copy(inst, &rebound))
            {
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
            fills,
            budget: Budget::of_function("MUT115 copies", self.f),
        };
        // The copy `__init__` stored was of state that outlives its call, a fact of that
        // function: no premise of the exact claim is read across functions.
        facts.borrowed = (facts.sites.iter())
            .map(|s| match s.init {
                Some(_) => (true, false),
                None => self.borrowed(&facts, s.copied),
            })
            .collect();
        facts
    }

    /// The shallow copies `__init__` (the function, a method of a project class) stores on
    /// `self` (`self.rows = list(rows)`) of state that outlives its call, by attribute. A copy
    /// that another store of the attribute may replace on a path after it is not kept: `self`
    /// may hold an object of its own there when `__init__` returns.
    pub(super) fn init_copies(&self, out: &mut InitCopies) {
        let (Some(class), Some(this)) = (&self.f.owner_class_qualname, self.f.params.first())
        else {
            return;
        };
        let facts = self.copy_facts();
        let shape = &self.ix.shape;
        // The stores into `self.<attr>`, by attribute: where each is, and the copy it stores.
        type Store = (BlockId, usize, Option<usize>);
        let mut stores: FxHashMap<&str, Vec<Store>> = FxHashMap::default();
        for (b, block) in self.f.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                let InstKind::AttrStore { obj, attr, value } = &inst.kind else {
                    continue;
                };
                if shape.copy_root(*obj) == this.var {
                    let site = facts.by_dst.get(&shape.copy_root(*value)).copied();
                    let site = site.filter(|s| facts.borrowed[*s].0);
                    let at = (BlockId(b as u32), i, site);
                    stores.entry(attr.as_str()).or_default().push(at);
                }
            }
        }
        let mut attrs: Vec<_> = stores.into_iter().collect();
        attrs.sort_unstable_by_key(|(attr, _)| *attr);
        for (attr, stores) in attrs {
            let replacements: Vec<(BlockId, usize)> = (stores.iter())
                .filter(|(_, _, site)| site.is_none())
                .map(|&(b, i, _)| (b, i))
                .collect();
            let replaced = |b: BlockId, i: usize| {
                !replacements.is_empty()
                    && (replacements.iter().any(|&(rb, ri)| rb == b && ri > i)
                        || self.reaches_any(&facts.budget, b, &replacements))
            };
            let kept = (stores.iter()).find_map(|&(b, i, site)| site.filter(|_| !replaced(b, i)));
            let Some(site) = kept else {
                continue;
            };
            let copy = &facts.sites[site];
            out.entry((class.clone(), attr.to_owned()))
                .or_insert_with(|| InitCopy {
                    maker: self.key.clone(),
                    span: copy.inst.span,
                    form: copy.form.clone(),
                    original: self.value_text(copy.copied),
                    attr: attr.to_owned(),
                    given: copy.given.clone(),
                    shares_attributes: copy.shares_attributes(),
                });
        }
    }

    /// Whether a path from the end of the block `from` reaches one of the blocks of `stores`
    /// (`from` itself when a loop runs it again): `true` once the walk spends `budget`.
    fn reaches_any(&self, budget: &Budget, from: BlockId, stores: &[(BlockId, usize)]) -> bool {
        let shape = &self.ix.shape;
        let next = |b: BlockId, out: &mut Vec<BlockId>| out.extend(shape.succs(b));
        let visit = |b: BlockId| match stores.iter().any(|(s, _)| *s == b) {
            true => Visit::Stop(()),
            false => Visit::Expand,
        };
        let reached = reach(budget, shape.succs(from), next, visit);
        reached.open_means(Some(())).is_some()
    }

    /// The copy `__init__` stored on `self` that the load `inst` of `self.<attr>` reads, in a
    /// method of the same class (not a static or class method, whose first parameter is no
    /// instance) that stores no value of its own there (`rebound`: the attributes it stores or
    /// deletes on `self`, gathered on the first need).
    fn init_copy(
        &self,
        inst: &'a Inst,
        rebound: &OnceCell<FxHashSet<&'a str>>,
    ) -> Option<CopySite<'a>> {
        let InstKind::AttrLoad { dst, obj, attr } = &inst.kind else {
            return None;
        };
        let class = self.f.owner_class_qualname.as_ref()?;
        let this = self.f.params.first()?.var;
        let shape = &self.ix.shape;
        let instance_method = !self
            .f
            .decorators
            .iter()
            .any(|d| matches!(d.rsplit('.').next(), Some("staticmethod" | "classmethod")));
        let init = self.init_copies.get(&(class.clone(), attr.clone()))?;
        let rebinds = || {
            let rebound = rebound.get_or_init(|| {
                (self.f.blocks.iter().flat_map(|b| &b.insts))
                    .filter_map(|i| match &i.kind {
                        InstKind::AttrStore { obj, attr, .. }
                        | InstKind::AttrDelete { obj, attr }
                            if shape.copy_root(*obj) == this =>
                        {
                            Some(attr.as_str())
                        }
                        _ => None,
                    })
                    .collect()
            });
            rebound.contains(attr.as_str())
        };
        (self.f.name != "__init__"
            && instance_method
            && shape.copy_root(*obj) == this
            && !rebinds())
        .then(|| CopySite {
            inst,
            dst: *dst,
            copied: *obj,
            kind: CopyKind::Other,
            form: init.form.clone(),
            given: init.given.clone(),
            keywords_known: false,
            init: Some(init),
        })
    }

    /// The copy an inlined comprehension makes of one value, element by element, into the empty
    /// container `inst` makes, and the stores filling it: each store into the container stores
    /// an element of that value (`[v for v in x]`, `{v for v in x}`, `[v for v in x.values()]`),
    /// the value of each of its items (`{k: v for k, v in x.items()}`), or its item under each of
    /// its keys (`{k: x[k] for k in x}`), and a dict stores it under the key the value holds it
    /// at. A comprehension that stores anything else holds objects of its own, and is no copy.
    /// Nor is one that stores only some of the elements (an `if` clause before the store) or
    /// files them under keys of its own (`{item.key: item for item in items}`): it finds or
    /// indexes the objects the code then changes on purpose, and keeps nothing apart.
    fn comprehension_copy(&self, inst: &'a Inst) -> Option<(CopySite<'a>, Vec<(BlockId, u32)>)> {
        let InstKind::AllocBuiltin { dst, kind, elems } = &inst.kind else {
            return None;
        };
        let made = match kind {
            heki_ir::BuiltinKind::List => ContainerKind::List,
            heki_ir::BuiltinKind::Set => ContainerKind::Set,
            heki_ir::BuiltinKind::Dict => ContainerKind::Dict,
            _ => return None,
        };
        if !elems.is_empty() {
            return None;
        }
        let mut copied: Option<(VarId, &'static [&'static str], bool)> = None;
        let mut fills = Vec::new();
        for u in self.ix.shape.readers(*dst) {
            let Use::Inst(b, i) = *u else { continue };
            let value = match &self.f.block(b).insts[i as usize].kind {
                InstKind::MethodCall {
                    recv,
                    method,
                    args,
                    synthesized: true,
                    ..
                } if recv == dst && matches!(method.as_str(), "append" | "add") => {
                    (*args.first()?, None)
                }
                InstKind::SubscriptStore {
                    obj,
                    index,
                    value,
                    is_slice: false,
                    ..
                } if obj == dst => (*value, Some(*index)),
                // An attribute store or deletion on the new list, set, or dict always raises
                // (their instances have no `__dict__`, and their methods are read-only), so it
                // leaves the container as it is, as a read does.
                InstKind::SubscriptStore { obj, .. }
                | InstKind::SubscriptDelete { obj, .. }
                | InstKind::MethodCall { recv: obj, .. }
                    if obj == dst =>
                {
                    return None;
                }
                _ => continue,
            };
            let (value, key) = value;
            let element = self.element_of(value)?;
            if !self.stores_every_element(b, &element)
                || key.is_some_and(|k| !self.at_source_key(&element, k))
            {
                return None;
            }
            if copied.is_some_and(|c| c.0 != element.copied) {
                return None;
            }
            copied = Some((element.copied, element.reads, element.by_name));
            fills.push((b, i));
        }
        let (copied, reads, by_name) = copied?;
        let kind = CopyKind::Container {
            made: Some(made),
            reads,
            by_name,
        };
        let site = CopySite {
            inst,
            dst: *dst,
            copied,
            kind,
            form: CopyForm::Syntax("a comprehension"),
            given: Some(BTreeSet::new()),
            keywords_known: true,
            init: None,
        };
        Some((site, fills))
    }

    /// The value whose element, item value, or item `v` is, as a comprehension iterates it, the
    /// methods iterating it reads (looked up by name for `x.values()` and `x.items()`), and the
    /// iteration yielding it.
    fn element_of(&self, v: VarId) -> Option<Element> {
        let shape = &self.ix.shape;
        let def = |w: VarId| shape.inst(shape.copy_root(w));
        // The value the iteration `w` is an element of reads, and the loop header yielding it.
        // The builder makes the iterator each iteration reads with `MakeIter`.
        let iterated = |w: VarId| {
            if let Some((header, inst)) = shape.defining(shape.copy_root(w))
                && let InstKind::IterNext { iter, .. } = &inst.kind
                && let Some(InstKind::MakeIter { iterable, .. }) = def(*iter).map(|i| &i.kind)
            {
                return Some((shape.copy_root(*iterable), header));
            }
            None
        };
        let view = |w: VarId, name: &str| match def(w).map(|i| &i.kind) {
            Some(InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            }) if method == name && args.is_empty() && kwargs.is_empty() => {
                Some(shape.copy_root(*recv))
            }
            _ => None,
        };
        let element = |copied, reads, by_name, header, key| Element {
            copied,
            reads,
            by_name,
            header,
            key,
        };
        let inst = def(v)?;
        match &inst.kind {
            InstKind::IterNext { .. } => {
                let (iterable, header) = iterated(v)?;
                Some(match view(iterable, "values") {
                    Some(x) => element(x, &["values"], true, header, SourceKey::None),
                    None => element(iterable, &["__iter__"], false, header, SourceKey::None),
                })
            }
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } if readonly::subscript_step(shape, inst, None) == ReturnStep::TARGET_ITEM => {
                let (items, header) = iterated(*obj)?;
                let x = view(items, "items")?;
                let key = SourceKey::ItemKey(shape.copy_root(*obj));
                (shape.int_const(*index) == Some(1)).then_some(element(
                    x,
                    &["items"],
                    true,
                    header,
                    key,
                ))
            }
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                ..
            } => {
                let (keys, header) = iterated(*index)?;
                let x = view(keys, "keys").unwrap_or(keys);
                let key = SourceKey::Iterated(shape.copy_root(*index));
                (x == shape.copy_root(*obj)).then_some(element(
                    x,
                    &["__iter__", "__getitem__"],
                    false,
                    header,
                    key,
                ))
            }
            _ => None,
        }
    }

    /// Whether the store at block `b` runs for every element of `element`'s iteration: on every
    /// path in its loop that goes back to the header for the next element, so no `if` clause
    /// (or `continue`) skips one. The store uses the element, so the header dominates it.
    fn stores_every_element(&self, b: BlockId, element: &Element) -> bool {
        let shape = &self.ix.shape;
        let dom = shape.dominators();
        (shape.preds(element.header).iter())
            .filter(|p| dom.dominates(element.header, **p))
            .all(|p| dom.dominates(b, *p))
    }

    /// Whether the key `k` a dict comprehension stores `element` under is the key the copied
    /// value holds it at.
    fn at_source_key(&self, element: &Element, k: VarId) -> bool {
        let shape = &self.ix.shape;
        let k = shape.copy_root(k);
        match element.key {
            SourceKey::None => false,
            SourceKey::Iterated(key) => k == key,
            SourceKey::ItemKey(item) => shape.inst(k).is_some_and(|inst| {
                matches!(
                    &inst.kind,
                    InstKind::SubscriptLoad { obj, index, is_slice: false, .. }
                        if shape.copy_root(*obj) == item
                            && shape.int_const(*index) == Some(0)
                            && readonly::subscript_step(shape, inst, None) == ReturnStep::TARGET_ITEM
                )
            }),
        }
    }

    /// The shallow copy `inst` makes, if any ([`readonly`]'s table, as `MUT202` follows it).
    fn copy_site(&self, inst: &'a Inst) -> Option<CopySite<'a>> {
        let dst = inst.kind.dst()?;
        let site = |copied, kind, form, given| CopySite {
            inst,
            dst,
            copied,
            kind,
            form,
            given,
            keywords_known: true,
            init: None,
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
                    site(
                        *obj,
                        kind,
                        CopyForm::Syntax("a slice"),
                        Some(BTreeSet::new()),
                    )
                })
            }
            InstKind::BinOp {
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                in_place: false,
                ..
            } => {
                let (copied, kind, given) = self.merge_copy(*lhs, *rhs)?;
                Some(site(copied, kind, CopyForm::Syntax("`|`"), Some(given)))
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
                let text = CopyForm::Syntax(text);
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
                    CopyForm::Call("model_copy()".to_owned())
                } else {
                    CopyForm::Call(format!(".{method}()"))
                };
                (recv, kind, text)
            }
            _ if shallow(None) => {
                let copied = *call.args.first()?;
                let alone = call.args.len() == 1 && call.kwargs.is_empty();
                let container = |made| CopyKind::Container {
                    made: Some(made),
                    reads: &["__iter__", "keys", "__getitem__"],
                    by_name: false,
                };
                let kind = match symbol {
                    "builtins.dict" | "builtins.frozendict" if alone => {
                        container(ContainerKind::Dict)
                    }
                    "builtins.list" if alone => container(ContainerKind::List),
                    "builtins.set" if alone => container(ContainerKind::Set),
                    "copy.copy" if alone => CopyKind::CopyCopy,
                    _ => CopyKind::Other,
                };
                let text = match (kind, symbol.rsplit_once('.')) {
                    (CopyKind::Container { .. }, Some((_, name))) => {
                        CopyForm::Call(format!("{name}(...)"))
                    }
                    (_, Some(_)) => CopyForm::Call(symbol.to_owned()),
                    (_, None) => CopyForm::Syntax("a shallow copy"),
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
            form: text,
            given,
            keywords_known,
            init: None,
        })
    }

    /// The copy the merge `lhs | rhs` makes, a new dict holding the values of both: of the value
    /// beside a dict display (`x | {}`, `{} | x`), whose display keys are values of the copy's
    /// own on the right (`x | {"k": v}`), and of the left value when both are dicts by their
    /// inferred classes (`x | other`, heuristic only: an item may be the right one's). Its keys
    /// and what it copies: `None` when both are displays, or a display key cannot be read.
    fn merge_copy(&self, lhs: VarId, rhs: VarId) -> Option<(VarId, CopyKind, BTreeSet<String>)> {
        let shape = &self.ix.shape;
        // The constant keys of a dict display, `Some(None)` when one cannot be read.
        let display = |v: VarId| match shape.inst(v).map(|i| &i.kind) {
            Some(InstKind::DictLiteral { entries, .. }) => Some(
                (entries.iter())
                    .map(|e| match e {
                        DictEntry::KeyValue { key, .. } => shape.str_const(*key).map(str::to_owned),
                        DictEntry::Unpack { .. } => None,
                    })
                    .collect::<Option<BTreeSet<String>>>(),
            ),
            _ => None,
        };
        let merged = |reads| CopyKind::Container {
            made: Some(ContainerKind::Dict),
            reads,
            by_name: false,
        };
        match (display(lhs), display(rhs)) {
            (Some(_), Some(_)) => None,
            (None, Some(keys)) => Some((lhs, merged(&["__or__"]), keys?)),
            // The right value's `__ror__` runs first when its class derives from `dict`.
            (Some(_), None) => Some((
                rhs,
                merged(&["__ror__", "keys", "__getitem__"]),
                BTreeSet::new(),
            )),
            (None, None) => {
                let dict = |v| {
                    self.class_of(v)
                        .is_some_and(|c| self.cx.decls.derives_from(c, "builtins.dict"))
                };
                (dict(lhs) && dict(rhs)).then(|| (lhs, CopyKind::Other, BTreeSet::new()))
            }
        }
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
    /// is how a container is changed while looping over it, and so is a walk over a sequence
    /// made of an iterable, [`Self::walks_an_iterable`]), and copies of copies. A load of a
    /// level the copy was given a value of its own, or that a store into the copy dominating
    /// the load rebinds, reads no part of it, and neither does an attribute load from a builtin
    /// container's copy ([`Step::AttrHolder`]). None past the budget.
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
                    InstKind::SubscriptLoad { obj, index, .. }
                        if self.walks_an_iterable(facts, *obj, *index) => {}
                    kind => {
                        if let Some((container, level)) = self.load_of(kind)
                            && !self.rebound_before(facts, container, &level, (b, i))
                        {
                            let step = match level {
                                Level::Attr(_) => Step::AttrHolder,
                                Level::Key(_) => Step::Holder,
                            };
                            out.push((container, step));
                        }
                    }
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

    /// Whether the item load `obj[index]` reads an element of a walk over a sequence the
    /// function made of an iterable, as an iteration over it would: `index` is the target of a
    /// loop over the builtin `range(...)` (through copies), and `obj` is `list(x)` or
    /// `tuple(x)` of a value heki does not know to be a list or tuple (an iterable, maybe a
    /// generator, that the function copies to index it). A copy of a known list or tuple, and a
    /// copy only a container has (`.copy()`, a slice, `copy.copy`), keeps the original apart.
    fn walks_an_iterable(&self, facts: &BelowCopies<'a>, obj: VarId, index: VarId) -> bool {
        let shape = &self.ix.shape;
        let over_range = (shape.iterated_by(shape.copy_root(index)))
            .and_then(|iterable| shape.inst(shape.copy_root(iterable)))
            .is_some_and(|inst| {
                matches!(&inst.kind, InstKind::Call { callee_var, callee, .. }
                if self.ix.builtin(*callee_var, callee) == Some("range"))
            });
        let Some(&site) = facts
            .by_dst
            .get(&shape.copy_root(obj))
            .filter(|_| over_range)
        else {
            return false;
        };
        let site = &facts.sites[site];
        let sequences = ["builtins.list", "builtins.tuple"];
        let made_by = self.call_of(site.inst).is_some_and(
            |call| matches!(&call.callee, Callee::External(s) if sequences.contains(&s.as_str())),
        );
        let known = (self.class_of(site.copied)).is_some_and(|class| {
            sequences
                .iter()
                .any(|s| self.cx.decls.derives_from(class, s))
        });
        made_by && !known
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

    /// Whether a store into the copy `container` holds (or a copy of the reference to it)
    /// rebinds `level` on every path to the load at `at`: a store of that very level dominates
    /// the load. A load of a level the copy call names (`replace(x, f=v)`,
    /// `model_copy(update={"f": v})`) reads none of the copied value's parts either.
    fn rebound_before(
        &self,
        facts: &BelowCopies<'a>,
        container: VarId,
        level: &Level,
        at: (BlockId, u32),
    ) -> bool {
        let root = self.ix.shape.copy_root(container);
        if let Some(&site) = facts.by_dst.get(&root)
            && facts.sites[site].given.is_some()
            && facts.sites[site].gives(level)
        {
            return true;
        }
        // A store under a key heki cannot read may store another one.
        if *level == Level::Key(None) {
            return false;
        }
        let stores = self.stores_into(facts, root);
        let Some(same) = stores.by_level.get(level) else {
            return false;
        };
        let dominators = self.ix.shape.dominators();
        // One step per store a load is checked against.
        facts.budget.take(same.len())
            && same.iter().any(|&(b, i)| {
                if b == at.0 {
                    i < at.1
                } else {
                    dominators.dominates(b, at.0)
                }
            })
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
        let mut stores = Stores::default();
        for (_, u) in &self.copy_uses(facts, root).uses {
            let Use::Inst(b, i) = *u else { continue };
            if facts.fills.contains(&(b, i)) {
                continue;
            }
            let (obj, level, value) = match &self.f.block(b).insts[i as usize].kind {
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
        let stores = Rc::new(stores);
        facts.stores.borrow_mut().insert(root, Rc::clone(&stores));
        stores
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

    /// The change `inst`, at `at`, makes below one of the copies, if any: the copy site, the
    /// value `inst` changes itself (`None`: a helper it calls makes the change), and the call to
    /// that helper.
    fn below_change(
        &self,
        facts: &BelowCopies<'a>,
        inst: &'a Inst,
        at: (BlockId, u32),
    ) -> Option<(usize, Option<VarId>, Vec<RelatedLocation>)> {
        let changed = match &inst.kind {
            InstKind::AttrStore { obj, .. }
            | InstKind::AttrDelete { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => Some(*obj),
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } => Some(*lhs).filter(|lhs| {
                self.class_of(*lhs)
                    .is_some_and(|t| mutable_builtin(self.cx.decls, t))
            }),
            _ => self.container_method_receiver(inst),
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
                // What a builtin container's copy shares is its items, never an attribute. An
                // attribute the copy was given an object of its own for before the call
                // (`shallow.children = []`) shares nothing either.
                let changes_below = |copy: &CopySite<'_>| {
                    facts_run.iter().any(|f| {
                        f.changed_param_attrs.get(&p).is_some_and(|attrs| {
                            // The elements the helper changes as it iterates the copy are those
                            // a loop over the copy changes on purpose ([`Self::copies_below`]).
                            let shared: BTreeSet<String> = (attrs.iter())
                                .filter(|a| match a.as_str() {
                                    heki_effect::ELEMENTS_PATH => {
                                        !f.changes_only_iterated_elements(p)
                                    }
                                    attr => {
                                        copy.shares_attributes()
                                            && !self.rebound_before(
                                                facts,
                                                var,
                                                &Level::Attr(attr.to_owned()),
                                                at,
                                            )
                                    }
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
                let mut helper = vec![self.cx.hop_location(&hop)];
                helper.extend(self.param_changes(key, p));
                return Some((site, None, helper));
            }
        }
        None
    }

    /// Where the project function `key` itself changes what its parameter `p` holds (its own
    /// changes, not those of the helpers it hands the value on to).
    fn param_changes(&self, key: &FuncKey, p: u8) -> Vec<RelatedLocation> {
        // The facts of `key` run at the call, so it is summarized: its file defines it.
        let index = self.cx.index;
        let summarized = index.file_of(key).zip(index.local_summary(key));
        (summarized.into_iter())
            .flat_map(|(path, local)| {
                let spans = local.param_change_sites.get(&p).into_iter().flatten();
                spans.map(move |span| (path, span))
            })
            .map(|(path, span)| {
                let message = format!("`{}` changes the object in place", key.qualname);
                self.cx.related_at(path, *span, message)
            })
            .collect()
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
            .filter(|(attr, w)| w.fills_lazily(attr))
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
        helper: Vec<RelatedLocation>,
    ) {
        let copy = &facts.sites[site];
        let exact = changed.is_some_and(|v| self.exact_below_copy(facts, inst, v, site));
        let shares = if exact { "shares" } else { "may share" };
        let path = &self.unit.input.path;
        let (original, maker, span) = match copy.init {
            Some(init) => (init.original.clone(), &init.maker, init.span),
            None => (self.value_text(copy.copied), &self.key, copy.inst.span),
        };
        let line = self.cx.line(path, span);
        let form = copy.form.text();
        let message = match copy.init {
            Some(init) => text![
                format!(
                    "`{}` changes in place an object that the shallow copy of {original} that `{}` stores in `self.{}` ({form}, line ",
                    self.key.qualname, maker.qualname, init.attr,
                ),
                line,
                format!(") {shares} with {original}")
            ],
            None => text![
                format!(
                    "`{}` changes in place an object that its shallow copy of {original} ({form}, line ",
                    self.key.qualname,
                ),
                line,
                format!(") {shares} with {original}")
            ],
        };
        let mut related =
            vec![
                self.cx
                    .related_at(path, span, copy.form.related(&maker.qualname, &original)),
            ];
        related.extend(helper);
        let target = self
            .f
            .source_var_name(copy.dst)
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
            &[],
        ) {
            d.certainty = tier.at_most(d.certainty);
            d.related = related;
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
        if self.rebound_before(facts, container, &level, at) {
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
        let given = copy.gives(level);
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
                    facts.fills.contains(&(b, i))
                        || self.copy_use_reads(
                            &self.f.block(b).insts[i as usize].kind,
                            *v,
                            container,
                        )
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
    /// of one (`self.options`), a global by its name. A value without a name the source writes
    /// (one the builder names itself, such as the result of `a or b`) is "the copied value".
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
                    match self.f.source_var_name(at) {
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
    "builtins.frozendict",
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
