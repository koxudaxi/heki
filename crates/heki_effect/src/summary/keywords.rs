//! The keywords a call passes by name, and the values it passes for the parameters an
//! argument list names (`CallSite::arguments`): written, or the entries of a mapping the function
//! builds and unpacks with `**` (a dict display, a merge of displays, `dict(...)`, `a | b`, or
//! one of several on different paths), the field values a library API builds its receiver's
//! class from (`EcosystemEntry::builds_receiver`), and the targets of a call its arguments can
//! bind.

use super::{Bindings, Call, Extractor};
use crate::resolver::{self, Callee, FunctionDecl, Val};
use crate::{ArgValue, ArgumentValues, FuncKey};
use heki_ir::walk::{Answer, Def, Facts, Join, Sparse, Use, Visit, fixpoint, reach};
use heki_ir::{BinOpKind, DictEntry, InstKind, VarId};
use heki_kb::{FieldValues, StubLayers};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// The most ways a mapping may be built that its entries are followed through: a phi of
/// displays is as many ways as its inputs, and merging two mappings is one way per pair of their
/// ways. Past it, the mapping may hold anything.
const MAPPING_WAYS: usize = 8;

/// The value a call passes for a keyword ([`Keywords::named`]).
#[derive(Clone, Copy)]
pub(super) enum KwArg<'c> {
    /// Written, or an entry of a mapping it unpacks.
    Var(VarId),
    /// Held by the `functools.partial` object called ([`Call::held`]), with what a call passing
    /// it knows of it; `None` where a mapping heki does not build may replace it.
    Held(Option<&'c heki_kb::ArgFact>),
}

/// The keywords a call passes by name on one way the mappings it unpacks may be built
/// ([`Extractor::keyword_ways`]).
#[derive(Clone)]
pub(super) struct Keywords<'c> {
    /// Each keyword written, each entry of a `**` operand the function builds, and each
    /// keyword held ([`KwArg`]).
    pub(super) named: Vec<(Cow<'c, str>, KwArg<'c>)>,
    /// Another `**` operand may pass any keyword.
    pub(super) open: bool,
    /// Two of `named` share a name: the call raises `TypeError`.
    pub(super) repeated: bool,
}

/// One way a mapping may be built: its entries, sorted by key, and whether it may hold other
/// keys too (a mapping heki does not follow was merged into it before them).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Way {
    entries: Vec<(String, VarId)>,
    open: bool,
}

impl Way {
    /// Bind `key` to `value`, over an entry of the key.
    fn set(&mut self, key: &str, value: VarId) {
        match self.entries.binary_search_by(|(k, _)| k.as_str().cmp(key)) {
            Ok(i) => self.entries[i].1 = value,
            Err(i) => self.entries.insert(i, (key.to_owned(), value)),
        }
    }

    /// Merge in a mapping that may hold any key: it may replace every entry.
    fn forget(&mut self) {
        self.entries.clear();
        self.open = true;
    }

    /// This way with the way `later` merged into it (`{**self, **later}`): the entries of
    /// `later` replace those of their keys, and the keys heki does not know that `later` may
    /// hold may replace every entry.
    fn merged(&self, later: &Way) -> Way {
        if later.open {
            return later.clone();
        }
        let mut out = self.clone();
        for (k, v) in &later.entries {
            out.set(k, *v);
        }
        out
    }
}

/// The ways a mapping value may be built ([`Extractor::mapping`]). The ways are shared: a mapping
/// kept for a value is read by every call unpacking it, and a read must not copy its entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ways {
    /// A dict the function builds, by each way it may be built (sorted, at most
    /// [`MAPPING_WAYS`]).
    Built(Rc<Vec<Way>>),
    /// A value heki does not build as a mapping, or one of more ways than [`MAPPING_WAYS`].
    Any,
}

impl Ways {
    /// `ways`, sorted and without repeats.
    fn built(mut ways: Vec<Way>) -> Self {
        ways.sort_unstable();
        ways.dedup();
        Self::Built(Rc::new(ways))
    }
}

/// A mapping may be built any way one of its sources may: the union of the ways, any value
/// once one source is.
impl Join for Ways {
    fn join(&mut self, other: &Self) -> bool {
        let (Self::Built(mine), Self::Built(theirs)) = (&mut *self, other) else {
            let grew = *self != Self::Any;
            *self = Self::Any;
            return grew;
        };
        let added: Vec<&Way> = theirs
            .iter()
            .filter(|way| mine.binary_search(way).is_err())
            .collect();
        if added.is_empty() {
            return false;
        }
        if mine.len() + added.len() > MAPPING_WAYS {
            *self = Self::Any;
            return true;
        }
        let mine = Rc::make_mut(mine);
        mine.extend(added.into_iter().cloned());
        mine.sort_unstable();
        true
    }

    fn weight(&self) -> usize {
        match self {
            Self::Built(ways) => ways.iter().map(|w| 1 + w.entries.len()).sum(),
            Self::Any => 1,
        }
    }
}

/// How the function builds a mapping value ([`Extractor::mapping`]).
enum Node {
    /// A mapping decided before, with its ways.
    Known(Ways),
    /// From parts, in order: a dict display, a `dict(...)` call, a `|` merge.
    Parts(Vec<Part>),
    /// A phi: the value of one of its inputs (each a copy root).
    Either(Vec<VarId>),
    /// Any other value, or a mapping something may change: it may hold anything.
    Leaf,
}

/// A part of a mapping built from parts ([`Node::Parts`]).
enum Part {
    /// An entry with a string constant key.
    Entry(String, VarId),
    /// The entries of another mapping (a copy root).
    Merge(VarId),
    /// An entry whose key heki cannot tell: it may replace every entry before it.
    Unknown,
}

impl Node {
    /// Add to `out` the mappings this one is built from.
    fn sources(&self, out: &mut Vec<VarId>) {
        match self {
            Self::Parts(parts) => out.extend(parts.iter().filter_map(|p| match p {
                Part::Merge(v) => Some(*v),
                Part::Entry(..) | Part::Unknown => None,
            })),
            Self::Either(inputs) => out.extend(inputs),
            Self::Known(_) | Self::Leaf => {}
        }
    }
}

/// [`CallSite::arguments`] from what each way a call may run passes for the marked parameters
/// (`None`: one where the call cannot run): the parameters every way passes, with the value
/// they agree on, or [`ArgValue::Dynamic`] where they differ.
pub(super) fn agreed_marks(
    each: impl IntoIterator<Item = Option<Vec<(String, ArgValue)>>>,
) -> Option<Box<ArgumentValues>> {
    let mut each = each.into_iter().map(|marks| {
        let mut marks = marks?;
        marks.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Some(marks)
    });
    let mut values = each.next()??;
    for other in each {
        let other = other?;
        values.retain_mut(|(name, value)| {
            let Ok(i) = other.binary_search_by(|(n, _)| n.as_str().cmp(name)) else {
                return false;
            };
            if other[i].1 != *value {
                *value = ArgValue::Dynamic;
            }
            true
        });
    }
    (!values.is_empty()).then(|| Box::new(ArgumentValues(values)))
}

/// Where a replace takes the fields' values from ([`Extractor::replaced_class`]): its keywords. A
/// field it leaves out holds the original's value, which no keyword names.
static REPLACE_CHANGES: FieldValues = FieldValues {
    keywords: true,
    arg: None,
    param: None,
    only_from_dict: false,
};

/// The key of `position` among a call's arguments in [`CallSite::arguments`], when an argument
/// list names it (`0="#"`): its decimal digits, which no parameter name is.
fn position_key(position: usize, marked: &FxHashSet<String>) -> Option<String> {
    Some(position.to_string()).filter(|key| marked.contains(key))
}

impl<'a> Extractor<'a> {
    /// [`Contracts::marked_params`], when `call` may pass them: a builtin calling the callees
    /// per item passes them no constant of the caller.
    pub(super) fn marked_params(&self, call: &Call<'_>) -> Option<&'a FxHashSet<String>> {
        let marked = self.contracts?.marked_params();
        (!marked.is_empty() && call.per_item.is_none()).then_some(marked)
    }

    /// [`CallSite::arguments`] of a call whose callee's parameters heki does not know (a class
    /// without a project `__init__`, a dataclass or a pydantic model; a value of unknown class):
    /// a keyword names its parameter, and a position is the one written.
    pub(super) fn keyword_marks(&self, call: &Call<'_>) -> Option<Box<ArgumentValues>> {
        let marked = self.marked_params(call)?;
        agreed_marks(self.keyword_ways(call).into_iter().map(|passed| {
            if passed.repeated {
                return None;
            }
            let keywords = (passed.named.iter())
                .filter(|(name, _)| marked.contains(name.as_ref()))
                .filter_map(|(name, v)| Some((name.to_string(), self.kw_value(*v)?)));
            let positions = (self.positional_slots(call, 0).into_iter())
                .filter_map(|(slot, v)| Some((position_key(slot, marked)?, self.arg_value(v)?)));
            Some(keywords.chain(positions).collect())
        }))
    }

    /// [`CallSite::arguments`] of a call of the library function or method `symbol`, bound to
    /// its parameters as the stubs declare them ([`heki_kb::StubLayers::signature`]); a method
    /// called through its class (`str.split(text, "#")`) takes its receiver first. Without a
    /// signature, or where heki cannot tell whether the receiver is bound, as
    /// [`Self::keyword_marks`]. A keyword naming a positional-only parameter binds none, and a
    /// call binding a parameter both by position and by keyword passes nothing.
    ///
    /// The marks of the last call asked are kept, keyed by its span, receiver binding and held
    /// keywords (the alternatives of one call span differ in them): the call's external access
    /// and its unbound record read the same marks, and a second extraction would take the mappings' entries
    /// from the walk budget again.
    pub(super) fn library_marks(
        &self,
        call: &Call<'_>,
        symbol: &str,
    ) -> Option<Box<ArgumentValues>> {
        let key = (call.span, call.recv_var, std::ptr::from_ref(call.held));
        if let Some((kept_key, kept, marks)) = &*self.last_library_marks.borrow()
            && *kept_key == key
            && kept == symbol
        {
            return marks.clone();
        }
        let marks = self.extract_library_marks(call, symbol);
        *self.last_library_marks.borrow_mut() = Some((key, symbol.to_owned(), marks.clone()));
        marks
    }

    fn extract_library_marks(&self, call: &Call<'_>, symbol: &str) -> Option<Box<ArgumentValues>> {
        let marked = self.marked_params(call)?;
        let types = self.cx.library;
        let Some(signature) = types.signature(symbol) else {
            return self.keyword_marks(call);
        };
        let receiver_written = match signature.kind {
            heki_kb::StubKind::Method => {
                match call.recv_var.and_then(|r| self.val(r)).map(Val::closed) {
                    Some(Val::Inst(..) | Val::Union(_) | Val::Super(_)) => 0,
                    Some(Val::Ref(_) | Val::Class(_)) => 1,
                    Some(Val::OneOf(_) | Val::Open(_)) | None => return self.keyword_marks(call),
                }
            }
            heki_kb::StubKind::Function | heki_kb::StubKind::OnClass => 0,
        };
        let keys = |position: usize| {
            let name = signature
                .positional(position)
                .filter(|n| marked.contains(*n));
            let name = name.map(str::to_owned);
            name.into_iter()
                .chain(position_key(position, marked))
                .collect()
        };
        let slots = self.positional_slots(call, 0);
        let written = slots.len().saturating_sub(receiver_written);
        agreed_marks(self.keyword_ways(call).into_iter().map(|passed| {
            // A keyword binding a parameter a position binds too raises `TypeError` before the
            // call runs, as a repeated keyword does.
            let doubled = (passed.named.iter()).any(|(name, _)| {
                signature
                    .keyword_position(name)
                    .is_some_and(|p| p < written)
            });
            if passed.repeated || doubled {
                return None;
            }
            let mut out = Vec::new();
            for (name, v) in &passed.named {
                let named = match signature.keyword_position(name) {
                    Some(position) => keys(position),
                    None if signature.names().any(|n| n == name.as_ref()) => Vec::new(),
                    None if marked.contains(name.as_ref()) => vec![name.to_string()],
                    None => Vec::new(),
                };
                self.bind_marks(&mut out, named, *v);
            }
            for &(slot, v) in &slots {
                if let Some(position) = slot.checked_sub(receiver_written) {
                    self.bind_marks(&mut out, keys(position), KwArg::Var(v));
                }
            }
            Some(out)
        }))
    }

    /// What a call passes for a keyword ([`Self::arg_value`]; a held one's fact,
    /// [`ArgValue::of_fact`], else [`ArgValue::Dynamic`] as for a written value). A held one a
    /// mapping heki does not build may replace is passed too, by a value heki cannot bound.
    pub(super) fn kw_value(&self, arg: KwArg<'_>) -> Option<ArgValue> {
        match arg {
            KwArg::Var(v) => self.arg_value(v),
            KwArg::Held(Some(fact)) => ArgValue::of_fact(fact).or_else(|| {
                // A float is no value an argument list names.
                let float = matches!(fact.literal, Some(heki_kb::LiteralValue::Float(_)));
                (!float).then_some(ArgValue::Dynamic)
            }),
            KwArg::Held(None) => Some(ArgValue::Dynamic),
        }
    }

    /// [`CallSite::arguments`] of a call building an instance of its receiver's class from
    /// `fields` ([`Self::built_receiver`]): the keywords, or the entries of the mapping passed
    /// there, as every way it may be built gives them.
    pub(super) fn field_marks(
        &self,
        call: &Call<'_>,
        fields: &FieldValues,
    ) -> Option<Box<ArgumentValues>> {
        if fields.keywords {
            return self.keyword_marks(call);
        }
        let marked = self.marked_params(call)?;
        let Ways::Built(ways) = self.mapping(self.field_mapping(call, fields)?) else {
            return None;
        };
        agreed_marks(ways.iter().map(|way| {
            let values = way
                .entries
                .iter()
                .filter(|(name, _)| marked.contains(name))
                .filter_map(|(name, v)| Some((name.clone(), self.arg_value(*v)?)));
            Some(values.collect())
        }))
    }

    /// The project class whose instance a call of the library API `symbol` builds without a
    /// project `__init__`, and where the fields' values come from: the class of the receiver, a
    /// class object or an instance (`EcosystemEntry::builds_receiver`), or the class of the
    /// object a call of the copy protocol copies ([`Self::copied_class`]), whose fields hold the
    /// original's values, or the class a replace calls ([`Self::replaced_class`]) with the
    /// changes it is given. A call building one only from a dict builds none from a value not
    /// established to be one.
    pub(super) fn built_receiver(
        &self,
        symbol: &str,
        call: &Call<'_>,
    ) -> Option<(String, Option<&'a FieldValues>)> {
        let entry = self.cx.catalog(symbol)?;
        let Some(fields) = entry.builds_receiver.as_ref() else {
            if let Some(how) = resolver::replace_protocol(symbol) {
                let built = self.replaced_class(how, call);
                return built.map(|class| (class, Some(&REPLACE_CHANGES)));
            }
            return self.copied_class(symbol, call).map(|class| (class, None));
        };
        let class = match self.val(call.recv_var?)?.closed() {
            Val::Ref(class) | Val::Class(class) | Val::Inst(class, _) => class,
            Val::Super(_) | Val::Union(_) | Val::OneOf(_) | Val::Open(_) => return None,
        };
        if !self.cx.project.is_project_class(class) {
            return None;
        }
        if fields.only_from_dict {
            let mapping = self.field_mapping(call, fields)?;
            let dict = matches!(self.mapping(mapping), Ways::Built(_))
                || matches!(self.val(mapping), Some(Val::Inst(c, _)) if c == "builtins.dict");
            if !dict {
                return None;
            }
        }
        Some((class.clone(), Some(fields)))
    }

    /// The project class of the object a call of the copy protocol `symbol`
    /// ([`resolver::copy_protocol_depth`]) makes a new instance of: its argument's, when the
    /// protocol copies the attributes there ([`resolver::ProjectDecls::copy_of`]). A hook of the
    /// project making the copy (`__copy__`, `__deepcopy__`, `__reduce_ex__`, a `copyreg`
    /// registration) decides what it returns, a deep copy handed a `memo` returns what the memo
    /// already holds for the original, and an object of no class heki knows, or one `*` or `**`
    /// unpacking passes, may be of any class: none is a construction here.
    fn copied_class(&self, symbol: &str, call: &Call<'_>) -> Option<String> {
        use resolver::BoundArg;
        let depth = resolver::copy_protocol_depth(symbol)?;
        let passed = |index: u8, keyword: &str| call.passed().bound((Some(index), Some(keyword)));
        let memo = depth == heki_kb::CopyDepth::Deep && passed(1, "memo") != BoundArg::Unbound;
        let BoundArg::Var(original) = passed(0, "x") else {
            return None;
        };
        if memo {
            return None;
        }
        let Val::Inst(class, _) = self.val(original)? else {
            return None;
        };
        let project = self.cx.project;
        let copied = project.is_project_class(class)
            && project.copy_of(class, depth, self.cx.kb) == resolver::CopyMade::Attributes;
        copied.then(|| class.clone())
    }

    /// The project class of the object a replace (`how`, [`resolver::replace_protocol`]) makes
    /// a new instance of by calling the original's class ([`resolver::ProjectDecls::replace_constructs`]):
    /// the original's, passed first by position. An object of no class heki knows, or one `*`
    /// unpacking passes, may be of any class. The changes bind fields by keyword, as a call of
    /// the class does, also from a `**` mapping.
    fn replaced_class(&self, how: resolver::Replace, call: &Call<'_>) -> Option<String> {
        let at = (Some(0), None);
        let resolver::BoundArg::Var(original) =
            resolver::bound_arg(call.args, call.kwargs, call.star_from, at)
        else {
            return None;
        };
        let Val::Inst(class, _) = self.val(original)? else {
            return None;
        };
        let project = self.cx.project;
        let built = project.is_project_class(class) && project.replace_constructs(class, how);
        built.then(|| class.clone())
    }

    /// The mapping `call` passes where `fields` takes the fields' values from.
    fn field_mapping(&self, call: &Call<'_>, fields: &FieldValues) -> Option<VarId> {
        call.passed().var((fields.arg, fields.param.as_deref()))
    }

    /// What `call` passes to `decl` (whose first positional argument binds parameter
    /// `offset`) for its parameters an argument list names (`marked`), as `bindings` binds them,
    /// with the name of a keyword landing in `**kwargs` as a parameter of its own. `None` when
    /// the call raises `TypeError` instead of running `decl` ([`Bindings::raises`]).
    pub(super) fn callee_marks(
        &self,
        call: &Call<'_>,
        decl: &FunctionDecl,
        offset: usize,
        bindings: &Bindings<'_>,
        marked: &FxHashSet<String>,
    ) -> Option<Vec<(String, ArgValue)>> {
        if bindings.raises(decl, offset) {
            return None;
        }
        // The receiver of a method is no position: the positions start after it.
        let receiver = usize::from(decl.is_method && !decl.is_staticmethod);
        let position = |slot: usize| {
            (slot.checked_sub(receiver)).and_then(|position| position_key(position, marked))
        };
        let keys = |p: usize| {
            let name = decl
                .param_names
                .get(p)
                .filter(|n| marked.contains(*n))
                .cloned();
            name.into_iter()
                .chain(decl.positional_param(p).and_then(position))
                .collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        for (name, v, p) in &bindings.keywords {
            let named = match p {
                Some(p) => keys(*p),
                // In `**kwargs`, the keyword passes nothing to a parameter of its name (a
                // positional-only one, or `*args` / `**kwargs` itself).
                None if decl.param_names.iter().any(|n| n == name) => Vec::new(),
                None if marked.contains(name.as_ref()) => vec![name.to_string()],
                None => Vec::new(),
            };
            self.bind_marks(&mut out, named, *v);
        }
        for &(slot, a) in &bindings.slots {
            let named = match decl.positional_param(slot) {
                Some(p) => keys(p),
                // Past the positional parameters, in `*args`.
                None => position(slot).into_iter().collect(),
            };
            self.bind_marks(&mut out, named, KwArg::Var(a));
        }
        for (p, c) in bindings.defaults(call, decl, offset) {
            let named = keys(p);
            if !named.is_empty()
                && let Some(value) = crate::ConstArg::of_fact(c).and_then(|c| ArgValue::decided(&c))
            {
                out.extend(named.into_iter().map(|k| (k, value.clone())));
            }
        }
        Some(out)
    }

    /// Add to `out` what `v` passes under each of `keys` ([`Self::kw_value`]).
    fn bind_marks(&self, out: &mut Vec<(String, ArgValue)>, keys: Vec<String>, v: KwArg<'_>) {
        if keys.is_empty() {
            return;
        }
        if let Some(value) = self.kw_value(v) {
            out.extend(keys.into_iter().map(|k| (k, value.clone())));
        }
    }

    /// How `call` binds the parameters of `decl`, whose first positional argument binds
    /// parameter `offset` (a bound receiver binds those before it).
    pub(super) fn bindings<'c>(
        &self,
        call: &Call<'c>,
        decl: &FunctionDecl,
        offset: usize,
    ) -> Bindings<'c> {
        self.bind(call, decl, offset, self.passed_keywords(call))
    }

    /// The targets of `call` (`callee`, which it resolves to) without the project functions the
    /// call raises `TypeError` for instead of running ([`Bindings::raises`]): such a function
    /// runs nothing there. A function is judged by its declaration only when that lists the
    /// parameters every call of it binds: it is called as defined, no other definition of the
    /// name differs ([`FunctionDecl::definitions_differ`]), and it is no `__init__`, which a
    /// construction passes what the metaclass's `__call__` passes. A call no target can take
    /// keeps them all: what it resolves to is then all heki has of what it runs. Where the
    /// call is awaited (`await obj.get()`), a function whose result cannot be
    /// awaited ([`FunctionDecl::result_never_awaitable`]) is dropped too: its body runs, but the
    /// `await` then raises `TypeError`, so the code that works never runs it there.
    pub(super) fn callable_targets(&self, callee: Callee, call: &Call<'_>) -> Callee {
        let Callee::Project(keys, binds_recv) = callee else {
            return callee;
        };
        // One target is kept whether or not the call can take it.
        if keys.len() < 2 {
            return Callee::Project(keys, binds_recv);
        }
        let passed = self.passed_keywords(call);
        let awaited = call.is_awaited;
        let (project, asker, kb) = (self.cx.project, self.cx.asker(), self.cx.kb);
        let takes = |key: &FuncKey| {
            project.function_decl(key).is_none_or(|decl| {
                if awaited && decl.result_never_awaitable(project, asker, kb) {
                    return false;
                }
                let offset = usize::from(binds_recv && !decl.is_staticmethod);
                let judged = decl.called_as_defined
                    && !decl.definitions_differ
                    && key.qualname.rsplit('.').next() != Some("__init__");
                if !judged {
                    return true;
                }
                let bindings = self.bind(call, decl, offset, passed.clone());
                !bindings.raises(decl, offset)
            })
        };
        let kept: Vec<bool> = keys.iter().map(takes).collect();
        if kept.iter().all(|&k| k) || !kept.contains(&true) {
            return Callee::Project(keys, binds_recv);
        }
        let mut kept = kept.into_iter();
        let keys = keys.into_iter().filter(|_| kept.next() == Some(true));
        Callee::Project(keys.collect(), binds_recv)
    }

    /// [`Self::bindings`] with the keywords `passed`.
    pub(super) fn bind<'c>(
        &self,
        call: &Call<'c>,
        decl: &FunctionDecl,
        offset: usize,
        passed: Keywords<'c>,
    ) -> Bindings<'c> {
        let keywords = passed.named.into_iter().map(|(name, v)| {
            let p = decl.keyword_param(&name);
            (name, v, p)
        });
        Bindings {
            slots: self.positional_slots(call, offset),
            keywords: keywords.collect(),
            unpacks: call.star_from.is_some() || passed.open,
            repeated: passed.repeated,
        }
    }

    /// The keywords `call` passes by name, whatever way the mappings it unpacks are built: the
    /// way when there is one, else those written and any other.
    pub(super) fn passed_keywords<'c>(&self, call: &Call<'c>) -> Keywords<'c> {
        let mut ways = self.keyword_ways(call);
        if ways.len() == 1 {
            return ways.swap_remove(0);
        }
        let written = call.kwargs.iter().filter_map(|(name, v)| {
            let name = name.as_deref()?;
            Some((Cow::Borrowed(name), KwArg::Var(*v)))
        });
        Keywords {
            named: written.collect(),
            open: true,
            repeated: false,
        }
    }

    /// The keywords `call` passes by name on each way the mappings it unpacks with `**` may be
    /// built ([`Self::mapping`]), which Python passes as written keywords: each one written, and
    /// the entries of the mapping on that way; a mapping heki does not build, or one that would
    /// make more than [`MAPPING_WAYS`] ways, may pass any keyword. Every call binds each entry of
    /// the mappings it unpacks, which the source does not repeat: the entries are taken from the
    /// function's budget, so that a wide display unpacked by many calls costs work linear in the
    /// function, and past the budget a mapping may pass any keyword.
    pub(super) fn keyword_ways<'c>(&self, call: &Call<'c>) -> Vec<Keywords<'c>> {
        let mut ways = vec![Keywords {
            named: Vec::new(),
            open: false,
            repeated: false,
        }];
        let mut unpacked = false;
        for (name, v) in call.kwargs {
            if let Some(name) = name {
                for way in &mut ways {
                    way.named
                        .push((Cow::Borrowed(name.as_str()), KwArg::Var(*v)));
                }
                continue;
            }
            let mapping = self.mapping(*v);
            let built: &[Way] = match &mapping {
                Ways::Built(built) if ways.len() * built.len() <= MAPPING_WAYS => built,
                Ways::Built(_) | Ways::Any => &[],
            };
            let bound: usize = built.iter().map(|w| w.entries.len()).sum::<usize>() * ways.len();
            if built.is_empty() || !self.walk_budget.take(bound) {
                for way in &mut ways {
                    way.open = true;
                }
                continue;
            }
            unpacked = true;
            ways = ways
                .iter()
                .flat_map(|way| {
                    built.iter().map(move |mapping| {
                        let mut out = way.clone();
                        let entries = mapping.entries.iter();
                        out.named
                            .extend(entries.map(|(k, v)| (Cow::Owned(k.clone()), KwArg::Var(*v))));
                        out.open |= mapping.open;
                        out
                    })
                })
                .collect();
        }
        // Written keywords never share a name; a mapping unpacked may repeat one.
        if unpacked {
            for way in &mut ways {
                let mut seen = FxHashSet::default();
                way.repeated = !way.named.iter().all(|(n, _)| seen.insert(n.as_ref()));
            }
        }
        // Python merges the call's keywords over those the object holds: one the call passes
        // replaces a held one, and a mapping heki does not build may replace any.
        for way in &mut ways {
            let replaced = way.open;
            for (name, fact) in &call.held.named {
                if !way.named.iter().any(|(n, _)| n.as_ref() == &**name) {
                    let fact = (!replaced).then_some(fact);
                    way.named.push((Cow::Borrowed(&**name), KwArg::Held(fact)));
                }
            }
            way.open |= call.held.open;
        }
        ways
    }

    /// The ways the mapping `var` holds through copies may be built, when it is a dict the
    /// function builds and nothing changes ([`Self::only_unpacked`]): a dict display with string
    /// constant keys ([`Self::resolved_str`]; a later entry of a key replaces an earlier one),
    /// one merging other mappings (`{**a, "k": v}`, `dict(a, k=v)`, `a | b`: the entries of a
    /// later one replace those of an earlier one, and one heki does not build may replace any),
    /// or a phi of such mappings (each input's ways).
    ///
    /// One walk over the mappings it is built from, then a fixpoint over them, so that a mapping
    /// a loop merges into itself is built again with what each pass adds. The answer of every
    /// mapping the fixpoint decides is kept, and a later walk stops at one: a chain of merges
    /// asked link by link takes one step per link. Past the budget, a mapping may hold anything.
    pub(super) fn mapping(&self, var: VarId) -> Ways {
        let root = self.shape.copy_root(var);
        if let Some(known) = self.mappings.borrow().get(&root) {
            return known.clone();
        }
        self.decide_mapping(root)
    }

    /// [`Self::mapping`] of the copy root `root`, decided with the mappings it is built from,
    /// and kept.
    fn decide_mapping(&self, root: VarId) -> Ways {
        let nodes: RefCell<Vec<(VarId, Node)>> = RefCell::new(Vec::new());
        let index: RefCell<FxHashMap<VarId, usize>> = RefCell::default();
        let next = |v: VarId, out: &mut Vec<VarId>| {
            let i = index.borrow()[&v];
            nodes.borrow()[i].1.sources(out);
        };
        let visit = |v: VarId| {
            let known = self.mappings.borrow().get(&v).cloned();
            let node = match known {
                Some(ways) => Node::Known(ways),
                None => self.mapping_node(v),
            };
            let mut nodes = nodes.borrow_mut();
            index.borrow_mut().insert(v, nodes.len());
            nodes.push((v, node));
            Visit::<()>::Expand
        };
        let walked = reach(&self.walk_budget, [root], next, visit);
        // Past the budget, the mappings it is built from are not all found.
        let decided =
            walked.and_then(|_| self.mapping_ways(nodes.into_inner(), index.into_inner()));
        decided.map(|kept| kept[0].clone()).open_means(Ways::Any)
    }

    /// The ways of the mappings `nodes` (the first asked, then the mappings each is built from,
    /// by `index`), each kept: a mapping built only from itself, which no path builds, holds
    /// nothing it could pass.
    fn mapping_ways(
        &self,
        nodes: Vec<(VarId, Node)>,
        index: FxHashMap<VarId, usize>,
    ) -> Answer<Vec<Ways>> {
        let mut readers: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        let mut sources = Vec::new();
        for (i, (_, node)) in nodes.iter().enumerate() {
            sources.clear();
            node.sources(&mut sources);
            for s in &sources {
                readers[index[s]].push(i);
            }
        }
        let spec = Sparse {
            nodes: nodes.len(),
            readers: &|i, out| out.extend(&readers[i]),
            // A mapping's ways only grow, to at most `MAPPING_WAYS` and then any.
            max_visits: (MAPPING_WAYS + 2) as u32,
        };
        let transfer = |i: usize, facts: &Facts<Ways>| -> Option<Ways> {
            let fact_of = |v: &VarId| facts.get(index[v]);
            match &nodes[i].1 {
                Node::Known(ways) => Some(ways.clone()),
                Node::Leaf => Some(Ways::Any),
                Node::Either(inputs) => {
                    let mut known = inputs.iter().filter_map(fact_of);
                    let mut out = known.next()?.clone();
                    for fact in known {
                        out.join(fact);
                    }
                    Some(out)
                }
                Node::Parts(parts) => built_from(parts, fact_of),
            }
        };
        fixpoint(&self.walk_budget, spec, transfer).map(|facts| {
            let ways: Vec<Ways> = facts
                .into_vec()
                .into_iter()
                .map(|fact| fact.unwrap_or(Ways::Any))
                .collect();
            let mut kept = self.mappings.borrow_mut();
            for ((v, _), fact) in nodes.iter().zip(&ways) {
                kept.entry(*v).or_insert_with(|| fact.clone());
            }
            ways
        })
    }

    /// How the function builds the copy root `root` as a mapping, when it does and nothing
    /// changes it.
    fn mapping_node(&self, root: VarId) -> Node {
        match self.shape.def(root) {
            Def::Phi(b, i) => {
                let phi = &self.f.block(b).phis[i as usize];
                Node::Either(
                    phi.incoming
                        .iter()
                        .map(|(_, v)| self.shape.copy_root(*v))
                        .collect(),
                )
            }
            Def::Inst(..) => {
                let parts = self
                    .shape
                    .inst(root)
                    .and_then(|i| self.mapping_parts(&i.kind));
                match parts {
                    Some(parts) if self.only_unpacked(root) => Node::Parts(parts),
                    _ => Node::Leaf,
                }
            }
            Def::Param | Def::None => Node::Leaf,
        }
    }

    /// The parts of the mapping the instruction `kind` builds: a dict display, `dict(...)` of at
    /// most one mapping and keywords, or `a | b` of two mappings the function builds.
    fn mapping_parts(&self, kind: &InstKind) -> Option<Vec<Part>> {
        let merge = |v: &VarId| Part::Merge(self.shape.copy_root(*v));
        match kind {
            InstKind::DictLiteral { entries, .. } => Some(
                entries
                    .iter()
                    .map(|entry| match entry {
                        DictEntry::KeyValue { key, value } => match self.resolved_str(*key) {
                            Some(key) => Part::Entry(key, *value),
                            None => Part::Unknown,
                        },
                        DictEntry::Unpack { dict } => merge(dict),
                    })
                    .collect(),
            ),
            InstKind::BinOp {
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                in_place: false,
                ..
            } if self.builds_mapping(*lhs) && self.builds_mapping(*rhs) => {
                Some(vec![merge(lhs), merge(rhs)])
            }
            _ => {
                let (args, kwargs) = self.dict_call(kind)?;
                let keywords = kwargs.iter().map(|(name, v)| match name {
                    Some(name) => Part::Entry(name.clone(), *v),
                    None => merge(v),
                });
                Some(args.iter().map(merge).chain(keywords).collect())
            }
        }
    }

    /// Whether the copy root of `v` is a mapping the function builds, or a phi that may be one
    /// ([`Self::mapping_parts`]), whatever its entries.
    fn builds_mapping(&self, v: VarId) -> bool {
        let root = self.shape.copy_root(v);
        match self.shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::DictLiteral { .. }) => true,
            Some(InstKind::BinOp {
                op: BinOpKind::BitOr,
                in_place: false,
                ..
            }) => true,
            Some(kind) => self.dict_call(kind).is_some(),
            None => matches!(self.shape.def(root), Def::Phi(..)),
        }
    }

    /// The positional arguments and keywords of a call of `dict` with at most one positional
    /// argument and no `*` unpacking.
    #[allow(clippy::type_complexity)]
    fn dict_call<'k>(
        &self,
        kind: &'k InstKind,
    ) -> Option<(&'k [VarId], &'k [(Option<String>, VarId)])> {
        let InstKind::Call {
            callee_var: Some(c),
            args,
            kwargs,
            star_from: None,
            ..
        } = kind
        else {
            return None;
        };
        let dict = matches!(self.cx.resolve_call(self.types.get(c)),
            Callee::External(s) if s == "builtins.dict");
        (dict && args.len() <= 1).then_some((args.as_slice(), kwargs.as_slice()))
    }

    /// The argument a call reads as a mapping without keeping it: the one of `dict(m)`, and the
    /// field values of a library API building its receiver's class from a mapping
    /// (`model_validate(m)`, `model_copy(update=m)`).
    fn read_mapping(&self, kind: &InstKind) -> Option<VarId> {
        if let Some((args, _)) = self.dict_call(kind) {
            return args.first().copied();
        }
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
        let Callee::External(symbol) = self.method_callee(*recv, method) else {
            return None;
        };
        let fields = self.cx.catalog(&symbol)?.builds_receiver.as_ref()?;
        let at = (fields.arg, fields.param.as_deref());
        (!fields.keywords)
            .then(|| resolver::passed_var(args, kwargs, *star_from, at))
            .flatten()
    }

    /// Whether no use of `root` can change the object it makes: each value holding it (`root`,
    /// its copies, and the phis merging them) is only copied, merged into another mapping (a
    /// `**` entry of a display, `dict(...)`, an operand of `|`), unpacked with `**` into a call,
    /// read as a mapping by a call building a class's instance from it, tested, returned, or
    /// raised.
    pub(super) fn only_unpacked(&self, root: VarId) -> bool {
        let shape = self.shape;
        let f = self.f;
        let keeps_entries = |v: VarId, u: &Use| match *u {
            Use::Inst(b, i) => match &f.block(b).insts[i as usize].kind {
                InstKind::Copy { .. }
                | InstKind::BinOp {
                    op: BinOpKind::BitOr,
                    in_place: false,
                    ..
                } => true,
                InstKind::DictLiteral { entries, .. } => entries.iter().all(|e| match e {
                    DictEntry::KeyValue { key, value } => *key != v && *value != v,
                    DictEntry::Unpack { .. } => true,
                }),
                kind @ (InstKind::Call { kwargs, .. } | InstKind::MethodCall { kwargs, .. }) => {
                    let unpacking = kwargs.iter().filter(|(k, x)| k.is_none() && *x == v);
                    let read = usize::from(self.read_mapping(kind) == Some(v));
                    kind.operands().iter().filter(|x| **x == v).count() == unpacking.count() + read
                }
                _ => false,
            },
            Use::Phi(..) | Use::Terminator(_) => true,
        };
        let holders = |v: VarId, out: &mut Vec<VarId>| {
            out.extend(shape.readers(v).iter().filter_map(|u| match *u {
                Use::Inst(b, i) => match &f.block(b).insts[i as usize].kind {
                    InstKind::Copy { dst, .. } => Some(*dst),
                    _ => None,
                },
                Use::Phi(b, i) => Some(f.block(b).phis[i as usize].dst),
                Use::Terminator(_) => None,
            }));
        };
        let walked = reach(&self.walk_budget, [root], holders, |v| {
            match shape.readers(v).iter().all(|u| keeps_entries(v, u)) {
                true => Visit::Expand,
                false => Visit::Stop(()),
            }
        });
        walked == Answer::Known(None)
    }
}

/// The ways a mapping built from `parts` may be built, from the ways of the mappings it merges
/// (`fact_of`; `None` until each has some).
fn built_from<'f>(parts: &[Part], fact_of: impl Fn(&VarId) -> Option<&'f Ways>) -> Option<Ways> {
    let mut ways = vec![Way::default()];
    for part in parts {
        let merged = match part {
            Part::Entry(key, value) => {
                ways.iter_mut().for_each(|w| w.set(key, *value));
                continue;
            }
            Part::Unknown => {
                ways.iter_mut().for_each(Way::forget);
                continue;
            }
            Part::Merge(v) => fact_of(v)?,
        };
        match merged {
            Ways::Built(merged) if ways.len() * merged.len() <= MAPPING_WAYS => {
                ways = ways
                    .iter()
                    .flat_map(|w| merged.iter().map(move |later| w.merged(later)))
                    .collect();
            }
            Ways::Built(_) => return Some(Ways::Any),
            Ways::Any => ways.iter_mut().for_each(Way::forget),
        }
    }
    Some(Ways::built(ways))
}
