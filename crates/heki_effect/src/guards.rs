//! Guards on execution effects: what makes an
//! effect not happen although the code reaching it runs.
//!
//! - **Input guards**: tests of the function's own inputs that dominate an effect, `if cache:`,
//!   `if x is None:`, `isinstance(x, T)`, `hasattr(x, "write")`, a comparison with literals
//!   (`x == "a"`, `x in ("a", "b")`) (also inside `and` / `or` /
//!   `not`, early returns, and conditional expressions), on a parameter or on an attribute of
//!   one that the function never assigns. A test of a value a phi merges (`buf = StringIO()`
//!   when `buf is None`, then `isinstance(buf, str)`) is read along each edge into the phi:
//!   the value that edge brings decides it, or is an input whose test it is, and the edge's
//!   own facts come with it. A call whose argument decides such a test against the effect (a
//!   constant, a value whose exact class the caller knows, the literal default of an omitted
//!   parameter, a test the caller has already made on the same input) does not reach the
//!   effect; an undecided test on a caller input becomes the caller's guard.
//!   An effect reached in several branches under different tests keeps the tests of each
//!   (`EffectGuards::paths`): a call reaches it unless it decides every branch against it.
//! - **Lazy initialization**: an effect inside the branch that only an unset attribute leads to
//!   (`if not self._sock:`, `if self._sock: return`), when every way out of the branch sets the
//!   attribute, runs at most once per object. `EffectGuards::once_per` records where the objects
//!   come from; a loop calling it on objects it does not construct does not run it per
//!   iteration. A test that also takes other conditions (`if self._sock is None or force:`)
//!   runs the branch once while they do not hold: a truthiness or `None` test of a parameter is
//!   decided at each call (`EffectGuards::forced`), and any other is assumed not to hold
//!   ([`forced`]). The recognition of the branch is shared with `MUT107`
//!   ([`lazy_init_branches`], without the branches other conditions lead to as well), and with it whether every way out sets the attribute
//!   ([`initializes`]) with the lazy fills of `MUT114`, `MUT202`, and `MUT115`
//!   (`cache_flow::SelfAttrWrite::in_lazy_init`). A `functools.cached_property` getter is one
//!   as a whole ([`kept_per`]), a module global set the same way is set once per process, and a
//!   local variable a loop carries (`if conn is None: conn = connect()`, or a first-iteration
//!   flag) once per run of the loop, also one a nested function sets (`nonlocal`) where that
//!   function is only called outside the loop. The keyed form is an item of a container held by an
//!   attribute or a module global, made where a lookup of a key misses and stored there on
//!   every way on ([`keyed_tests`]), once per holder and key; a function a `functools` cache
//!   keeps is one as a whole, once per distinct arguments. A loop that drops what one of them
//!   keeps runs it again in each iteration (`CallSite::kept_drops`, [`KeptSlot`]): it calls
//!   `cache_clear()` on the cached function, empties, deletes from or rebinds the container
//!   holding the items, or sets the attribute or global to `None` or deletes it, on a way that
//!   goes round the loop again (not right before `break`, `return`, or `raise`). A container
//!   or an object heki cannot tell apart from the one kept counts as that one.
//! - **Loop exits**: a call every way on from which leaves the loop (`break`, `return`,
//!   `raise`) runs at most once per run of it.
//! - **Finished futures**: waiting on a future known to be done returns at once
//!   ([`LocalGuards::finished_at`]): under `if f.done():`, or once `await asyncio.wrap_future(f)`
//!   has returned; the catalog says which calls wait and which awaits finish a future.
//!
//! The local facts are computed here (`LocalGuards`), and one transfer ([`through_call`]) maps
//! a callee's guards across a call site for both the fixpoint and the rules. Anything not
//! recognized keeps the effect.

use crate::capacity::{ParamCapacities, bound_capacity};
use crate::handlers::{Clause, with_exit};
use crate::resolver::{ProjectDecls, Val, aliases_of};
use crate::{
    ArgBinding, ArgOrigin, ArgView, BoundCallee, CallDrop, CallSite, CallTests, ConstArg,
    ConstClass, DroppedSlot, EffectGuards, EffectSummary, ExitTests, GuardSubject, GuardTest,
    InputGuard, KeptDrop, KeptSlot, MayGiven, SiteRole, Slot, ValueTest,
};
use heki_ir::walk::{Answer, Budget, Closure, Def, FnShape, Join, Or, Use, Visit, reach};
use heki_ir::{
    BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, Inst, InstKind, IrFunction,
    NaturalLoop, PhiNode, Terminator, UnaryOpKind, VarId,
};
use heki_kb::{ArgFact, EffectiveEcosystemKb, ExecEffectKind, LiteralValue};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeMap;

// --------------------------------------------------------------------------- the summary facts

impl EffectGuards {
    /// No guard at all: the effect runs whenever the function does.
    pub fn is_trivial(&self) -> bool {
        self.inputs.is_empty()
            && self.paths.never()
            && self.once_per.is_none()
            && self.bounded_queue.is_none()
    }

    /// The tests of the function's inputs of each way to the effect: those of
    /// [`Self::paths`], or `inputs` alone.
    fn path_tests(&self) -> Vec<Vec<InputGuard>> {
        if self.paths.never() {
            return vec![self.inputs.iter().cloned().collect()];
        }
        self.paths.alternatives().to_vec()
    }

    /// The effect runs where the tests of one of `all` (one at least) hold: the tests they all
    /// need go to `inputs`, and the ways themselves to `paths` while there are two or more
    /// within the bounds of [`MayGiven`].
    fn set_paths(&mut self, all: &[Vec<InputGuard>]) {
        self.inputs = (all[0].iter())
            .filter(|t| all.iter().all(|p| p.contains(t)))
            .cloned()
            .collect();
        let mut paths = MayGiven::default();
        if all.len() > 1 {
            for p in all {
                paths.add(p.clone());
            }
        }
        let kept = paths.alternatives().len() > 1 && !paths.always();
        self.paths = if kept { paths } else { MayGiven::default() };
    }

    /// Drop the tests of the function's inputs `keep` refuses, from every way.
    pub(crate) fn retain_inputs(&mut self, keep: impl Fn(&InputGuard) -> bool) {
        let all: Vec<Vec<InputGuard>> = (self.path_tests().into_iter())
            .map(|p| p.into_iter().filter(|g| keep(g)).collect())
            .collect();
        self.set_paths(&all);
    }

    /// The guards of two occurrences together: the tests of the inputs each needs, lazy
    /// initialization only when both are lazy (from the parameters of either, forced where
    /// either is), and a bounded queue only when both wait on the same one.
    pub(crate) fn join(&mut self, other: &Self) {
        let all: Vec<Vec<InputGuard>> = (self.path_tests().into_iter())
            .chain(other.path_tests())
            .collect();
        self.set_paths(&all);
        self.once_per = self.once_per.zip(other.once_per).map(|(a, b)| a | b);
        if self.once_per.is_some() {
            self.kept = union(&self.kept, &other.kept);
            self.forced.join(&other.forced);
        } else {
            self.kept = Vec::new();
            self.forced = MayGiven::default();
        }
        self.bounded_queue = self
            .bounded_queue
            .filter(|p| other.bounded_queue == Some(*p));
    }
}

/// A function that runs at most once per object of the parameters in `roots`, as a whole: a
/// `functools.cached_property` getter (`EffectSummary::is_cached_property`, its `self`), whose
/// first read stores its result in the instance's `__dict__`, which the later reads return, or
/// a function a `functools` cache keeps the results of (`EffectSummary::cached_per_arguments`,
/// every parameter). Every effect it reaches, through any callee, is then a lazy initialization
/// of those objects, unless its own guards bound it by fewer. `slot` is what keeps the result.
pub(crate) fn kept_per(s: &mut EffectSummary, roots: u64, slot: &KeptSlot) {
    let effects: Vec<ExecEffectKind> = s
        .direct_exec_effects
        .iter()
        .chain(&s.transitive_exec_effects)
        .copied()
        .collect();
    for e in effects {
        let g = s.exec_guards.entry(e).or_default();
        g.once_per = Some(match g.once_per {
            Some(m) if m.count_ones() < roots.count_ones() => m,
            _ => roots,
        });
        // The function itself runs once, whatever forces a branch in it.
        g.forced = MayGiven::default();
        g.kept = union(&g.kept, std::slice::from_ref(slot));
    }
}

/// The slots of `a` and `b`, sorted and without repeats.
fn union(a: &[KeptSlot], b: &[KeptSlot]) -> Vec<KeptSlot> {
    let mut out: Vec<KeptSlot> = a.iter().chain(b).cloned().collect();
    out.sort();
    out.dedup();
    out
}

/// Record one more occurrence of `effect` with guards `occ`; `had`: the function already
/// reaches the effect (an effect without an entry is unguarded).
pub(crate) fn add_occurrence(
    guards: &mut BTreeMap<ExecEffectKind, EffectGuards>,
    effect: ExecEffectKind,
    had: bool,
    occ: &EffectGuards,
) {
    if !had {
        if !occ.is_trivial() {
            guards.insert(effect, occ.clone());
        }
        return;
    }
    if let Some(g) = guards.get_mut(&effect) {
        g.join(occ);
        if g.is_trivial() {
            guards.remove(&effect);
        }
    }
}

impl ConstArg {
    /// The constant a literal is (`None` for a literal of unknown class).
    pub fn of_literal(literal: &ConstLiteral) -> Option<Self> {
        let (class, truthy) = match literal {
            ConstLiteral::None => (ConstClass::None, Some(false)),
            ConstLiteral::Bool(b) => (ConstClass::Bool, Some(*b)),
            ConstLiteral::Int(n) => (ConstClass::Int, Some(*n != 0)),
            ConstLiteral::Float(text) => (
                ConstClass::Float,
                text.parse::<f64>().ok().map(|x| x != 0.0),
            ),
            ConstLiteral::Str(s) => (ConstClass::Str, Some(!s.is_empty())),
            ConstLiteral::Bytes => (ConstClass::Bytes, None),
            ConstLiteral::Ellipsis => (ConstClass::Other, Some(true)),
            ConstLiteral::Other => return None,
        };
        let positive = match literal {
            ConstLiteral::Int(n) => Some(*n > 0),
            _ => None,
        };
        Some(Self {
            class,
            truthy,
            positive,
        })
    }

    /// Whether no run can take an element from the value or add one to it: `None`, a bool, a
    /// number, or an empty string or tuple. An item, `get`, `pop`, `setdefault`, or
    /// `__getitem__` of one raises, and iterating it gives nothing.
    pub fn has_no_elements(&self) -> bool {
        match self.class {
            ConstClass::None | ConstClass::Bool | ConstClass::Int | ConstClass::Float => true,
            ConstClass::Str | ConstClass::Bytes | ConstClass::Tuple => self.truthy == Some(false),
            _ => false,
        }
    }

    /// The constant view of `fact`, when its class is exact and one of [`ConstClass`].
    pub fn of_fact(fact: &ArgFact) -> Option<Self> {
        if !fact.exact {
            return None;
        }
        Some(Self {
            class: ConstClass::of_name(fact.class.as_deref()?)?,
            truthy: fact.truthy,
            positive: match fact.literal {
                Some(LiteralValue::Int(n)) => Some(n > 0),
                _ => None,
            },
        })
    }

    /// The outcome of `test` on this value, when the value decides it.
    fn decide(&self, test: &GuardTest) -> Option<bool> {
        match test {
            GuardTest::Truthy => self.truthy.or_else(|| self.class.decide(test)),
            _ => self.class.decide(test),
        }
    }
}

/// The fact of a literal: the argument a literal default binds ([`crate::FunctionDecl`]'s
/// `defaults`), as a call passing the literal knows it.
pub(crate) fn literal_fact(literal: &ConstLiteral) -> Option<ArgFact> {
    let c = ConstArg::of_literal(literal)?;
    Some(ArgFact {
        literal: crate::resolver::literal_value(literal),
        names_file: matches!(literal, ConstLiteral::Str(text) if heki_kb::sqlite::part_names_file(text)),
        class: Some(c.class.name().to_owned()),
        exact: true,
        truthy: c.truthy,
        ..ArgFact::default()
    })
}

/// The outcome of `test` on a value `fact` describes, when the value decides it. A value the
/// caller's own parameter holds (`of_param`) and that passes no case of a test of cases leaves the
/// test to the caller's callers, which may pass one selecting a case (R6), as [`given`] does: its
/// class says nothing of the literal a case may test.
pub(crate) fn fact_outcome(fact: &ArgFact, test: &GuardTest, of_param: bool) -> Option<bool> {
    match test {
        GuardTest::Value(t)
            if of_param
                && matches!(&**t, ValueTest::Cases { cases, .. }
                    if !cases.iter().any(|(case, uri, _)| case.holds(fact, *uri))) =>
        {
            None
        }
        GuardTest::Value(t) => t.outcome(fact),
        GuardTest::Equals(literals) => {
            let c = ConstArg::of_fact(fact)?;
            match &fact.literal {
                Some(value) => equal_to_one(value, literals),
                None => c.decide(test),
            }
        }
        _ => ConstArg::of_fact(fact)?.decide(test),
    }
}

/// Whether the constant `value` equals one of `literals` as `==` compares them: strings by
/// their text, numbers by their value (`True == 1`). A float with a fraction is not compared.
fn equal_to_one(value: &LiteralValue, literals: &[LiteralValue]) -> Option<bool> {
    let value = EqualityKey::of(value)?;
    let mut found = false;
    for literal in literals {
        found |= EqualityKey::of(literal)? == value;
    }
    Some(found)
}

/// What `==` compares of a literal: the text of a string, the value of a number.
#[derive(PartialEq)]
enum EqualityKey<'l> {
    Text(&'l str),
    Number(i64),
}

impl<'l> EqualityKey<'l> {
    /// The key of `literal`; none for a float with a fraction or past the integers a float
    /// holds exactly.
    fn of(literal: &'l LiteralValue) -> Option<Self> {
        const EXACT: f64 = 9_007_199_254_740_992.0;
        match literal {
            LiteralValue::Str(text) => Some(Self::Text(text)),
            LiteralValue::Bool(b) => Some(Self::Number(i64::from(*b))),
            LiteralValue::Int(n) => Some(Self::Number(*n)),
            LiteralValue::Float(f) => {
                (f.fract() == 0.0 && f.abs() <= EXACT).then_some(Self::Number(*f as i64))
            }
        }
    }
}

/// What a test of a [`crate::MustExec::given`] chain comes to at a call binding `b`.
pub(crate) enum Given {
    Holds,
    Fails,
    /// The caller's own parameter decides it: its callers do.
    Caller(u8),
}

/// [`Given`] of `test` at a call binding `b`: the caller's own parameter hands it on to its
/// callers, as a value computed from its parameters leaves a case to them (R6); any other value
/// passes a test of cases as the call decides its own argument, one heki cannot evaluate passing
/// none of them (R6), and a test of states by its class.
pub(crate) fn given(b: &ArgBinding, test: &ValueTest) -> Given {
    let caller = match &b.input {
        Some(GuardSubject { param, attr: None }) => Some(*param),
        _ => None,
    };
    let decided = match test {
        ValueTest::Cases { .. } if caller.is_some() || b.from_params => None,
        ValueTest::Cases { .. } => test.outcome(b.fact.as_deref().unwrap_or(&ArgFact::default())),
        ValueTest::States(_) => b.fact.as_deref().and_then(|f| test.outcome(f)),
    };
    match (decided, caller) {
        (Some(true), _) => Given::Holds,
        (Some(false), _) | (None, None) => Given::Fails,
        (None, Some(q)) => Given::Caller(q),
    }
}

impl ValueTest {
    /// The outcome on a value `fact` describes: the first case it passes, or `otherwise`; the
    /// one of its class among the states.
    pub(crate) fn outcome(&self, fact: &ArgFact) -> Option<bool> {
        match self {
            Self::Cases { cases, otherwise } => Some(
                cases
                    .iter()
                    .find(|(case, uri, _)| case.holds(fact, *uri))
                    .map_or(*otherwise, |(_, _, outcome)| *outcome),
            ),
            Self::States(states) => {
                let class = fact.class.as_deref()?;
                states
                    .iter()
                    .find(|(state, _)| state == class)
                    .map(|(_, outcome)| *outcome)
            }
        }
    }
}

/// Classes besides the builtin types whose relation to every [`ConstClass`] is fixed: an
/// instance of one of those is an instance of one of these exactly when its MRO names it.
/// `os.PathLike` is implemented by none of them, and the `io` ABCs register only the `io`
/// implementations.
const DECIDED_CLASSES: &[&str] = &[
    "io.BufferedIOBase",
    "io.BufferedRWPair",
    "io.BufferedRandom",
    "io.BufferedReader",
    "io.BufferedWriter",
    "io.BytesIO",
    "io.FileIO",
    "io.IOBase",
    "io.RawIOBase",
    "io.StringIO",
    "io.TextIOBase",
    "io.TextIOWrapper",
    "os.PathLike",
];

/// The attributes of the file protocol, for which `hasattr` on a value of a [`ConstClass`] is
/// decided: the buffers have every one but `__fspath__`, the builtin values none but
/// `__iter__` of the strings and containers, in every Python version.
const FILE_PROTOCOL: &[&str] = &[
    "__enter__",
    "__exit__",
    "__fspath__",
    "__iter__",
    "__next__",
    "close",
    "fileno",
    "flush",
    "getvalue",
    "isatty",
    "read",
    "readable",
    "readline",
    "readlines",
    "seek",
    "seekable",
    "tell",
    "truncate",
    "writable",
    "write",
    "writelines",
];

/// Every [`ConstClass`].
const CONST_CLASSES: [ConstClass; 13] = [
    ConstClass::None,
    ConstClass::Bool,
    ConstClass::Int,
    ConstClass::Float,
    ConstClass::Str,
    ConstClass::Bytes,
    ConstClass::List,
    ConstClass::Tuple,
    ConstClass::Set,
    ConstClass::Dict,
    ConstClass::StringIo,
    ConstClass::BytesIo,
    ConstClass::Other,
];

/// The builtin kinds of displays and comprehensions, with their classes.
const DISPLAY_CLASSES: [(BuiltinKind, ConstClass); 4] = [
    (BuiltinKind::List, ConstClass::List),
    (BuiltinKind::Tuple, ConstClass::Tuple),
    (BuiltinKind::Set, ConstClass::Set),
    (BuiltinKind::Dict, ConstClass::Dict),
];

impl ConstClass {
    /// The class of a display or comprehension of `kind`.
    fn of_builtin(kind: BuiltinKind) -> Option<Self> {
        DISPLAY_CLASSES
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, class)| *class)
    }

    /// The buffer class a call of `module.name` constructs.
    fn of_buffer(module: &str, name: &str) -> Option<Self> {
        match (module, name) {
            ("io" | "_io", "StringIO") => Some(Self::StringIo),
            ("io" | "_io", "BytesIO") => Some(Self::BytesIo),
            _ => None,
        }
    }

    /// The class's name ([`ArgFact::class`]).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Other => "builtins.ellipsis",
            _ => self.mro()[0],
        }
    }

    /// The class named `name` ([`Self::name`]).
    fn of_name(name: &str) -> Option<Self> {
        CONST_CLASSES.into_iter().find(|c| c.name() == name)
    }

    /// The outcome of `test` on every value of this class: truthiness only for the buffers,
    /// which define neither `__bool__` nor `__len__`. A catalog test reads more of the value
    /// than its class ([`fact_outcome`]).
    fn decide(self, test: &GuardTest) -> Option<bool> {
        match test {
            GuardTest::Truthy => matches!(self, Self::StringIo | Self::BytesIo).then_some(true),
            GuardTest::IsNone => Some(self == Self::None),
            GuardTest::IsInstance(t) => self.is_instance(t),
            // `None` equals no literal: a value of another class needs its constant.
            GuardTest::Equals(_) => (self == Self::None).then_some(false),
            GuardTest::HasAttr(_) | GuardTest::Value(_) => self.has_attr(test.attr()?),
        }
    }

    /// The classes an instance of this class is an instance of, among the builtin types and
    /// [`DECIDED_CLASSES`].
    fn mro(self) -> &'static [&'static str] {
        match self {
            Self::None => &["builtins.NoneType", "builtins.object"],
            Self::Bool => &["builtins.bool", "builtins.int", "builtins.object"],
            Self::Int => &["builtins.int", "builtins.object"],
            Self::Float => &["builtins.float", "builtins.object"],
            Self::Str => &["builtins.str", "builtins.object"],
            Self::Bytes => &["builtins.bytes", "builtins.object"],
            Self::List => &["builtins.list", "builtins.object"],
            Self::Tuple => &["builtins.tuple", "builtins.object"],
            Self::Set => &["builtins.set", "builtins.object"],
            Self::Dict => &["builtins.dict", "builtins.object"],
            Self::StringIo => &[
                "io.StringIO",
                "io.TextIOBase",
                "io.IOBase",
                "builtins.object",
            ],
            Self::BytesIo => &[
                "io.BytesIO",
                "io.BufferedIOBase",
                "io.IOBase",
                "builtins.object",
            ],
            Self::Other => &[],
        }
    }

    /// `isinstance(value, classes)`: true when a class is in the value's MRO. False when every
    /// class is a builtin type or one of [`DECIDED_CLASSES`] outside it, or when the MRO alone
    /// decides the test ([`crate::InstanceTest::nominal`]): the value is an instance of exactly
    /// this class, and no project class is on its MRO. Otherwise unknown.
    fn is_instance(self, test: &crate::InstanceTest) -> Option<bool> {
        let mro = self.mro();
        if test.classes.iter().any(|c| mro.contains(&c.as_str())) {
            return Some(true);
        }
        let decided = |c: &String| {
            DECIDED_CLASSES.contains(&c.as_str())
                || c.strip_prefix("builtins.")
                    .is_some_and(|b| BuiltinKind::from_name(b).is_some())
        };
        (test.nominal || (!mro.is_empty() && test.classes.iter().all(decided))).then_some(false)
    }

    /// `hasattr(value, name)` for a [`FILE_PROTOCOL`] name. A buffer can gain attributes of its
    /// own (it has a `__dict__`), so only the ones its class has are decided; a builtin value
    /// has only its class's.
    fn has_attr(self, name: &str) -> Option<bool> {
        if !FILE_PROTOCOL.contains(&name) {
            return None;
        }
        match self {
            Self::StringIo | Self::BytesIo => (name != "__fspath__").then_some(true),
            Self::Str | Self::Bytes | Self::List | Self::Tuple | Self::Set | Self::Dict => {
                Some(name == "__iter__")
            }
            Self::None | Self::Bool | Self::Int | Self::Float => Some(false),
            Self::Other => None,
        }
    }
}

/// What the caller knows of `test` on `subject` from the tests `known` that hold at the call.
fn known_outcome(known: &[InputGuard], subject: &GuardSubject, test: &GuardTest) -> Option<bool> {
    known
        .iter()
        .filter(|k| &k.subject == subject)
        .find_map(|k| match (&k.test, test) {
            (a, b) if a == b => Some(k.holds),
            // `None` is falsy; a truthy value is not `None`.
            (GuardTest::IsNone, GuardTest::Truthy) | (GuardTest::Truthy, GuardTest::IsNone)
                if k.holds =>
            {
                Some(false)
            }
            // An instance of one of `cs` is an instance of any superset of `cs`, and not an
            // instance of `cs` is not an instance of any subset.
            (GuardTest::IsInstance(cs), GuardTest::IsInstance(ds))
                if k.holds && cs.classes.iter().all(|c| ds.classes.contains(c)) =>
            {
                Some(true)
            }
            (GuardTest::IsInstance(cs), GuardTest::IsInstance(ds))
                if !k.holds && ds.classes.iter().all(|d| cs.classes.contains(d)) =>
            {
                Some(false)
            }
            _ => None,
        })
}

/// What a callee's test of one of its inputs comes to at a call.
enum TestAtCall {
    Holds,
    Fails,
    /// A test of the caller's own input, in its terms.
    Caller(InputGuard),
    /// A test of a value the caller cannot tell: it may pass.
    Open,
}

/// [`TestAtCall`] of the callee's test `g` at a call binding its subject's parameter to a value
/// whose own outcome of the test is `outcome` (when the value decides it), or to the caller's
/// input `input` (which the caller `changed` in place somewhere: a test of the object's state
/// is then not a test of the caller's input), where the caller's tests `known` hold.
fn test_at_call(
    g: &InputGuard,
    outcome: Option<bool>,
    input: Option<&GuardSubject>,
    changed: bool,
    known: &[InputGuard],
) -> TestAtCall {
    if g.subject.attr.is_none()
        && let Some(outcome) = outcome
    {
        return if outcome == g.holds {
            TestAtCall::Holds
        } else {
            TestAtCall::Fails
        };
    }
    if changed && tests_state(g) {
        return TestAtCall::Open;
    }
    let subject = match (input, &g.subject.attr) {
        (Some(GuardSubject { param, attr: None }), attr) => GuardSubject {
            param: *param,
            attr: attr.clone(),
        },
        (Some(input), None) => input.clone(),
        _ => return TestAtCall::Open,
    };
    match known_outcome(known, &subject, &g.test) {
        Some(outcome) if outcome != g.holds => TestAtCall::Fails,
        Some(_) => TestAtCall::Holds,
        None => TestAtCall::Caller(InputGuard {
            subject,
            test: g.test.clone(),
            holds: g.holds,
        }),
    }
}

/// Whether `g` tests the state of a parameter itself, which a change in place may turn: not
/// `None`, its class, or the presence of an attribute.
fn tests_state(g: &InputGuard) -> bool {
    g.subject.attr.is_none()
        && !matches!(
            g.test,
            GuardTest::IsNone | GuardTest::IsInstance(_) | GuardTest::HasAttr(_)
        )
}

/// Whether `g` tests the state of one of the parameters `inputs` (bit `i`: parameter `i`).
fn tests_state_of(g: &InputGuard, inputs: u64) -> bool {
    tests_state(g) && 1u64.checked_shl(u32::from(g.subject.param)).unwrap_or(0) & inputs != 0
}

/// `given` without the tests of the state of the parameters `inputs`, which a callee may have
/// filled before them ([`opened`]).
pub(crate) fn without_state_tests(given: &MayGiven, inputs: u64) -> MayGiven {
    if inputs == 0 {
        return given.clone();
    }
    let mut out = MayGiven::default();
    for tests in given.alternatives() {
        out.add((tests.iter().filter(|g| !tests_state_of(g, inputs)).cloned()).collect());
    }
    out
}

/// `at` where the caller's inputs `filled` (bit `i`: parameter `i`) may have been filled before
/// it: their state at a callee's test, or at one of the tests holding there, is not what the
/// caller was passed. A test of their `None`-ness or class still is (`ArgView::ChangedInput`).
pub(crate) fn opened(at: &CallTests, filled: u64) -> Cow<'_, CallTests> {
    if filled == 0 {
        return Cow::Borrowed(at);
    }
    let is_filled = |p: u8| 1u64.checked_shl(u32::from(p)).unwrap_or(0) & filled != 0;
    let args = (at.args.iter())
        .map(|(p, view)| match view {
            ArgView::Input(s) if s.attr.is_none() && is_filled(s.param) => {
                (*p, ArgView::ChangedInput(s.clone()))
            }
            view => (*p, view.clone()),
        })
        .collect();
    let known = (at.known.iter())
        .filter(|g| !tests_state_of(g, filled))
        .cloned()
        .collect();
    Cow::Owned(CallTests { args, known })
}

impl CallTests {
    /// What a call binding `params` tells, where the caller's tests `known` hold.
    pub(crate) fn of_call(params: &[ArgOrigin], known: &[InputGuard]) -> Self {
        let args = (params.iter().enumerate().take(64))
            .filter_map(|(p, o)| {
                let b = o.binding.as_ref()?;
                let view = match (b.constant(), &b.input) {
                    (Some(c), _) => ArgView::Const(c),
                    (None, Some(input)) if b.input_changed => ArgView::ChangedInput(input.clone()),
                    (None, Some(input)) => ArgView::Input(input.clone()),
                    (None, None) => return None,
                };
                Some((u8::try_from(p).ok()?, view))
            })
            .collect();
        Self {
            args,
            known: known.to_vec(),
        }
    }
}

/// What a fact the callee may have where tests of its inputs pass (`given`) comes to at a call
/// that `at` describes: each alternative's tests in the caller's terms, with the tests holding
/// where the call runs, and without the alternatives the call decides against.
pub(crate) fn given_at_call(given: &MayGiven, at: &CallTests) -> MayGiven {
    let mut out = MayGiven::default();
    'alternatives: for alternative in given.alternatives() {
        let mut tests = at.known.clone();
        for g in alternative {
            let arg = (at.args.iter()).find_map(|(p, a)| (*p == g.subject.param).then_some(a));
            let (outcome, input, changed) = match arg {
                Some(ArgView::Const(c)) => (c.decide(&g.test), None, false),
                Some(ArgView::Input(input)) => (None, Some(input), false),
                Some(ArgView::ChangedInput(input)) => (None, Some(input), true),
                None => (None, None, false),
            };
            match test_at_call(g, outcome, input, changed, &at.known) {
                TestAtCall::Fails => continue 'alternatives,
                TestAtCall::Caller(t) => tests.push(t),
                TestAtCall::Holds | TestAtCall::Open => {}
            }
        }
        out.add(tests);
    }
    out
}

/// The tests under which a function returns, through its exits `exits` (bits of `exit_tests`),
/// a value that a call `at` describes gets from its callee under `when` (none: whatever is
/// passed): per exit, [`given_at_call`] with the tests holding at the exit known too.
pub(crate) fn returned_given(
    when: Option<&MayGiven>,
    at: &CallTests,
    exit_tests: Option<&ExitTests>,
    exits: u64,
) -> MayGiven {
    let always = MayGiven::given(Vec::new());
    let when = when.unwrap_or(&always);
    let no_tests = ExitTests::default();
    let mut out = MayGiven::default();
    for tests in exit_tests.unwrap_or(&no_tests).of(exits) {
        let mut at = at.clone();
        at.known.extend(tests.iter().cloned());
        out.join(&given_at_call(when, &at));
    }
    out
}

/// What a test a callee's way to an effect is behind comes to at a call
/// (`witness::ways_at_call`).
pub(crate) enum NeedAtCall {
    /// The argument decides it against the way: the call does not take it.
    Fails,
    /// A test of the caller's own parameter, in its terms.
    Caller(InputGuard),
    /// It holds, or nothing at the call decides it.
    Open,
}

/// [`NeedAtCall`] of the callee's test `g` at the call at `site` binding `bc`: decided by a
/// constant, or by the class the caller types the argument with ([`instance_outcome`]).
pub(crate) fn need_at_call(g: &InputGuard, site: &CallSite, bc: &BoundCallee) -> NeedAtCall {
    need_at_call_typed(g, site, bc, None)
}

/// [`need_at_call`], where `annotated` gives, for a caller parameter passed as itself, the MRO
/// of the class its annotation names (R2: the argument is an instance of it or of a subclass),
/// and an `isinstance` test of a container ABC is decided by the family of the argument's class
/// too ([`family_outcome`]). Without `annotated`, a test of a parameter passed as itself is the
/// caller's callers' to decide.
pub(crate) fn need_at_call_typed(
    g: &InputGuard,
    site: &CallSite,
    bc: &BoundCallee,
    annotated: Option<&dyn Fn(u8) -> Option<Vec<String>>>,
) -> NeedAtCall {
    let arg = bc.params.get(usize::from(g.subject.param));
    let Some(b) = arg.and_then(|a| a.binding.as_ref()) else {
        return NeedAtCall::Open;
    };
    let of_param = matches!(b.input, Some(GuardSubject { attr: None, .. }));
    let outcome = (b.fact.as_deref())
        .and_then(|f| fact_outcome(f, &g.test, of_param))
        .or_else(|| arg.and_then(|a| instance_outcome(a, &g.test)))
        .or_else(|| {
            annotated
                .zip(arg)
                .and_then(|(by, a)| typed_outcome(g, b, a, by))
        });
    match test_at_call(g, outcome, b.input.as_ref(), b.input_changed, &site.guards) {
        TestAtCall::Fails => NeedAtCall::Fails,
        TestAtCall::Caller(t) => NeedAtCall::Caller(t),
        TestAtCall::Holds | TestAtCall::Open => NeedAtCall::Open,
    }
}

/// The outcome of the callee's test `g` on the argument `a` bound as `b`, by the family of the
/// class it is an instance of ([`family_outcome`]): the class the caller's annotation names for
/// a caller parameter passed as itself (`annotated`), else the class the caller types the
/// argument with.
fn typed_outcome(
    g: &InputGuard,
    b: &ArgBinding,
    a: &ArgOrigin,
    annotated: &dyn Fn(u8) -> Option<Vec<String>>,
) -> Option<bool> {
    let line = match (&b.input, a.class.as_deref()) {
        (Some(GuardSubject { param, attr: None }), _) if g.subject.attr.is_none() => {
            annotated(*param)?
        }
        (_, Some(line)) => line.mro.clone(),
        _ => return None,
    };
    family_outcome(&line, &g.test)
}

/// The outcome of the callee's `isinstance` test `g` of its parameter itself on the argument
/// bound as `b`, by the class the caller's own parameter passed as itself is an instance of
/// ([`ArgBinding::param_class`], [`family_outcome`]). The class the caller types another value
/// with is not enough: a call's annotated result or a loop's item typed `Model` may be `None`
/// where the annotation says `Optional[Model]`.
fn class_outcome(b: &ArgBinding, g: &InputGuard) -> Option<bool> {
    if g.subject.attr.is_some() {
        return None;
    }
    family_outcome(&b.param_class.as_deref()?.mro, &g.test)
}

/// The outcome of the `isinstance` test `test` on an argument of the class the caller types it
/// with: true when a tested class is on its MRO; false when it is an instance of exactly its
/// class and the test is decided by the MRO alone ([`crate::InstanceTest::nominal`]).
fn instance_outcome(arg: &ArgOrigin, test: &GuardTest) -> Option<bool> {
    let (GuardTest::IsInstance(t), Some(line)) = (test, arg.class.as_deref()) else {
        return None;
    };
    if t.classes.iter().any(|c| line.mro.contains(c)) {
        return Some(true);
    }
    (arg.exact && t.nominal).then_some(false)
}

/// The outcome of the `isinstance` test `test` on an instance of the first class of `mro` or of
/// a subclass: true when a tested class is on `mro`, or is a class of a container family
/// (`list`, `dict`, `set`, their `typing` aliases and ABCs) at a level that admits a class of
/// `mro` (`isinstance(x, Mapping)` for a `dict`: CPython registers `dict` with `Mapping`, and a
/// subclass keeps it). Nothing else is decided: a subclass may derive from more classes.
pub(crate) fn family_outcome(mro: &[String], test: &GuardTest) -> Option<bool> {
    let GuardTest::IsInstance(t) = test else {
        return None;
    };
    let members: Vec<_> = mro
        .iter()
        .filter_map(|c| crate::ContainerFamily::of(c))
        .collect();
    let holds = t.classes.iter().any(|c| {
        mro.contains(c)
            || crate::ContainerFamily::level_of(c).is_some_and(|(kind, level)| {
                members
                    .iter()
                    .any(|m| m.kind == kind && level.admits(m.role))
            })
    });
    holds.then_some(true)
}

/// What a callee's effect becomes in the caller at one call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Through {
    /// Its guards in the caller's terms, per call of the caller: the call's own guards and the
    /// callee's undecided tests of caller inputs.
    pub guards: EffectGuards,
    /// The loops around the call across whose iterations it runs at most once per object, and
    /// the objects stay the same (`SiteEffect::once_loops`).
    pub once_loops: u64,
}

/// The loops around a call whose other calls reset, on the same object, what a lazy
/// initialization keeps (`heki_rules`' loop resets): the call runs again in each of their
/// iterations.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ResetLoops {
    /// What the caller's own lazy initialization around the call keeps ([`CallSite::kept`]).
    pub(crate) own: u64,
    /// What the callee's lazy initialization of the effect keeps.
    pub(crate) callee: u64,
}

/// `bc` as the tests of the callee `facts` describes read it: an empty list, dict or set display
/// bound to a parameter the callee changes in place, itself or through its calls (`save(row, [])`
/// with `validate(row, errors)` filling `errors` in `save`), may hold items at a test there, so it
/// decides no truthiness test. A test made before the change is not told apart.
pub(crate) fn tested_binding<'b>(
    bc: &'b BoundCallee,
    facts: &EffectSummary,
) -> Cow<'b, BoundCallee> {
    // The callee's own changes leave its tests open already ([`GuardInputs::changed_inputs`]).
    let opened = |p: usize, o: &ArgOrigin| {
        let changed = u8::try_from(p).is_ok_and(|p| {
            (facts.mutated_param_paths.get(&p)).is_some_and(|paths| paths.contains(""))
        });
        changed
            && (o.binding.as_ref().and_then(ArgBinding::constant)).is_some_and(|c| {
                use ConstClass::{Dict, List, Set};
                c.truthy == Some(false) && matches!(c.class, List | Dict | Set)
            })
    };
    if !(bc.params.iter().enumerate()).any(|(p, o)| opened(p, o)) {
        return Cow::Borrowed(bc);
    }
    let mut out = bc.clone();
    for (p, o) in out.params.iter_mut().enumerate() {
        if opened(p, o) {
            let fact = o.binding.as_mut().and_then(|b| b.fact.as_deref_mut());
            fact.into_iter().for_each(|f| f.truthy = None);
        }
    }
    Cow::Owned(out)
}

/// Map the guards `callee` of one effect of `bc` across `site`: `None` when an argument or a
/// test the caller has made decides a guard against the effect (it does not run here). A queue
/// a call binds is bounded when `capacities` shows what it gives the parameter bounded. At the
/// site of a callable a project helper runs (`CallSite::handed_by`), `handed` is the helper as
/// the call binds it and the guards of its own calls of the parameter: the effect runs only
/// where the helper's call does, so those are mapped across the call first. `drops` are the
/// caller's ([`EffectSummary::drops`]): those its other calls make drop what the callee keeps.
/// `resets` are the loops around `site` whose other calls reset what a lazy initialization keeps
/// on the same object (`heki_rules`' loop resets).
pub(crate) fn through_call(
    site: &CallSite,
    bc: &BoundCallee,
    callee: Option<&EffectGuards>,
    handed: Option<(&BoundCallee, &EffectGuards)>,
    capacities: &ParamCapacities,
    drops: &[CallDrop],
    resets: ResetLoops,
) -> Option<Through> {
    let Through {
        mut guards,
        mut once_loops,
    } = match handed {
        Some((helper, calls)) => {
            let own = ResetLoops {
                callee: 0,
                ..resets
            };
            through_call(site, helper, Some(calls), None, capacities, drops, own)?
        }
        None => Through {
            guards: EffectGuards {
                inputs: site.guards.iter().cloned().collect(),
                paths: MayGiven::default(),
                once_per: site.once_per,
                forced: site.forced.clone(),
                bounded_queue: None,
                kept: site.kept.clone(),
            },
            once_loops: site.once_loops & !resets.own,
        },
    };
    let Some(callee) = callee else {
        return Some(Through { guards, once_loops });
    };
    let binding = |p: usize| bc.params.get(p).and_then(|o| o.binding.as_ref());
    if let Some(p) = callee.bounded_queue.map(usize::from) {
        // The caller's own parameter: its calls decide. Anything else is decided here: a queue
        // not known to be bounded does not wait.
        match binding(p).and_then(|b| b.input.as_ref()) {
            Some(GuardSubject { param, attr: None }) => guards.bounded_queue = Some(*param),
            _ if capacities.bounded(&bound_capacity(site, bc, p)) => {}
            _ => return None,
        }
    }
    // Each way to the effect in the callee whose tests the call does not decide against, in the
    // caller's terms, on each of the call's own.
    let own = guards.path_tests();
    let mut paths = Vec::new();
    'paths: for path in callee.path_tests() {
        let mut tests = Vec::new();
        for g in &path {
            let Some(b) = binding(usize::from(g.subject.param)) else {
                continue;
            };
            let of_param = matches!(b.input, Some(GuardSubject { attr: None, .. }));
            let outcome = (b.fact.as_deref())
                .filter(|_| g.subject.attr.is_none())
                .and_then(|f| fact_outcome(f, &g.test, of_param))
                .or_else(|| class_outcome(b, g));
            match test_at_call(g, outcome, b.input.as_ref(), b.input_changed, &site.guards) {
                TestAtCall::Fails => continue 'paths,
                TestAtCall::Caller(t) => tests.push(t),
                TestAtCall::Holds | TestAtCall::Open => {}
            }
        }
        paths.extend(own.iter().map(|o| [o.as_slice(), &tests].concat()));
    }
    if paths.is_empty() {
        return None;
    }
    guards.set_paths(&paths);
    // What forces the callee's lazy initialization, in the caller's terms: a call passing a
    // flag set, or one heki cannot tell, runs it on every call.
    let forced = if callee.forced.never() {
        MayGiven::default()
    } else {
        given_at_call(
            &callee.forced,
            &CallTests::of_call(&bc.params, &site.guards),
        )
    };
    if let Some(roots) = callee.once_per.filter(|_| !forced.always()) {
        // Per call: the objects come from the arguments, unless one is constructed here.
        // Per iteration of a loop: unless one is constructed inside that loop. Where the
        // callee's facts run elsewhere than at the call (a generator iterated later), the
        // arguments' loops are not those of the facts: no loop is relaxed.
        let mut per_call = Some(0u64);
        let mut stays = if site.role == SiteRole::Call {
            u64::MAX
        } else {
            0
        };
        for p in (0..64).filter(|p| roots & (1u64 << p) != 0) {
            match binding(p) {
                Some(b) if !b.derived_fresh => {
                    per_call = per_call.map(|m| m | b.derived_params);
                    stays &= b.stays_in_loops;
                }
                Some(b) => {
                    per_call = None;
                    stays &= b.stays_in_loops;
                }
                None => {
                    per_call = None;
                    stays = 0;
                }
            }
        }
        // A drop anywhere in the caller of what the callee keeps makes each call of the caller
        // run the effect again: only the loops that do not drop it run it once. So does a loop
        // that goes round after the call raised, which stored nothing.
        let dropped = dropped_loops(site, bc, &callee.kept, drops);
        // A callee no flag forces runs it once also under a caller's guard a flag may force
        // (`if _outer is None or force: _outer = inner()`, `inner` caching on its own).
        let supersedes = guards.once_per.is_none() || forced.never() && !guards.forced.never();
        if supersedes && per_call.is_some() && dropped.is_none() && site.caught_in_loops == 0 {
            guards.once_per = per_call;
            guards.forced = forced.clone();
            guards.kept = callee
                .kept
                .iter()
                .flat_map(|k| kept_by_caller(k, bc))
                .collect();
            guards.kept.sort();
            guards.kept.dedup();
        }
        if forced.never() {
            once_loops |= stays & !dropped.unwrap_or(0) & !resets.callee & !site.caught_in_loops;
        }
    }
    Some(Through { guards, once_loops })
}

/// A slot a callee keeps, in the caller's terms: an attribute of the objects of the caller's
/// parameters the argument may come from, or of an object it cannot name by a parameter.
fn kept_by_caller(slot: &KeptSlot, bc: &BoundCallee) -> Vec<KeptSlot> {
    let KeptSlot::Attr {
        param: Some(p),
        attr,
        container,
        direct,
        presence,
    } = slot
    else {
        return vec![slot.clone()];
    };
    let arg = bc.params.get(usize::from(*p));
    let params = arg
        .and_then(|o| o.binding.as_ref())
        .map_or(0, |b| b.derived_params);
    // The caller's parameter passed as it is: the same object, not one reached through it.
    let passed = |q: u8| arg.is_some_and(|a| a.param == Some((q, None)));
    let attr_of = |param: Option<u8>| KeptSlot::Attr {
        param,
        attr: attr.clone(),
        container: *container,
        direct: *direct && param.is_some_and(passed),
        presence: *presence,
    };
    if params == 0 {
        return vec![attr_of(None)];
    }
    (0..64u8)
        .filter(|q| params & (1u64 << q) != 0)
        .map(|q| attr_of(Some(q)))
        .collect()
}

/// The most drops a function's summary keeps ([`EffectSummary::drops`]): the first in the order
/// of their slots, kinds and parameters, whichever way the function makes them. A drop past
/// them is not seen, and a call it would drop keeps its callee's guard.
pub(crate) const DROPS_LIMIT: usize = 32;

/// Add `d` to the drops of a function ([`EffectSummary::drops`]): one entry per slot, kind and
/// parameters, made only through one call while no other way makes it. The list is kept in the
/// order of those, so it is the same whatever order the function's calls are solved in.
pub(crate) fn add_drop(drops: &mut Vec<CallDrop>, d: CallDrop) {
    fn key(k: &CallDrop) -> (&DroppedSlot, bool, bool, u64) {
        (&k.slot, k.resets, k.deletes, k.params)
    }
    match drops.binary_search_by(|k| key(k).cmp(&key(&d))) {
        Ok(at) => {
            let k = &mut drops[at];
            k.only_via = k.only_via.filter(|via| d.only_via == Some(*via));
            k.lasts.join(&d.lasts);
        }
        Err(at) if at < DROPS_LIMIT => {
            drops.insert(at, d);
            drops.truncate(DROPS_LIMIT);
        }
        Err(_) => {}
    }
}

/// The drop `d` of a callee in the terms of the caller calling it at `site` bound by `bc`: an
/// attribute's by the caller's parameters the arguments come from, of any object when one
/// comes from elsewhere. `None` when every object is one the caller constructs, as the one a
/// construction binds to the first parameter of its `__init__`.
pub(crate) fn drop_in_caller(d: &CallDrop, site: &CallSite, bc: &BoundCallee) -> Option<CallDrop> {
    let mut params = 0;
    for p in (0..64usize).filter(|p| d.params & (1u64 << p) != 0) {
        if p == 0 && site.constructs.is_some() {
            continue;
        }
        match (bc.params.get(p)).and_then(|o| o.binding.as_ref()) {
            Some(b) if b.derived_fresh && b.derived_params == 0 => {}
            Some(b) if b.derived_params != 0 => params |= b.derived_params,
            _ => return Some(d.in_call(0, site, false, bc)),
        }
    }
    // A reset of an attribute lasts only on the object the caller's own parameter binds: one
    // read from it is another object, whose drop names no parameter to its callers.
    let same_object = match d.slot {
        DroppedSlot::Global(_) => true,
        DroppedSlot::Attr(_) => {
            params.is_power_of_two()
                && (bc.params.get(d.params.trailing_zeros() as usize))
                    .is_some_and(|a| a.param == Some((params.trailing_zeros() as u8, None)))
        }
        DroppedSlot::Container | DroppedSlot::Cache(_) => false,
    };
    let lasts = site.drops_last && same_object && !d.lasts.never();
    (d.params == 0 || params != 0).then(|| d.in_call(params, site, lasts, bc))
}

impl CallDrop {
    /// This drop made through the call at `site`, of the objects of `params`, lasting where it
    /// lasts in the callee when `lasts`.
    fn in_call(&self, params: u64, site: &CallSite, lasts: bool, bc: &BoundCallee) -> Self {
        Self {
            slot: self.slot.clone(),
            resets: self.resets,
            deletes: self.deletes,
            params,
            only_via: Some(site.span),
            lasts: if lasts {
                given_at_call(&self.lasts, &CallTests::of_call(&bc.params, &site.guards))
            } else {
                MayGiven::default()
            },
        }
    }

    /// Whether the reset may still be in place when the call at `site` bound by `bc` returns:
    /// what the call passes can decide the callee's tests against it (`close(force=False)`).
    pub fn lasts_at(&self, site: &CallSite, bc: &BoundCallee) -> bool {
        !self.lasts.never()
            && !given_at_call(&self.lasts, &CallTests::of_call(&bc.params, &site.guards)).never()
    }
}

/// The loops around `site` whose body drops one of the slots in `kept`, `None` when the caller
/// drops none of them. A callee that keeps nothing heki can name loses it to any drop of the
/// caller's own. A drop the caller makes through its other calls (`drops`) of a slot the callee
/// keeps is one anywhere in it: no loop around `site` runs the callee once.
fn dropped_loops(
    site: &CallSite,
    bc: &BoundCallee,
    kept: &[KeptSlot],
    drops: &[CallDrop],
) -> Option<u64> {
    let holds = |p: u8, i: usize| {
        (bc.params.get(usize::from(p)))
            .and_then(|o| o.binding.as_ref())
            .is_none_or(|b| b.holds_dropped & (1u64 << i.min(63)) != 0)
    };
    let drops_kept = |slot: &KeptSlot, i: usize, d: &KeptDrop| {
        may_drop(slot, &d.slot, d.resets, d.deletes, |p| {
            p.is_none_or(|p| holds(p, i))
        })
    };
    // An argument the caller constructs is not the object a drop of its parameters' drops.
    let other = |p: Option<u8>, d: &CallDrop| {
        (p.and_then(|p| bc.params.get(usize::from(p))))
            .and_then(|o| o.binding.as_ref())
            .is_none_or(|b| !(b.derived_fresh && b.derived_params == 0 && d.params != 0))
    };
    let by_calls = (drops.iter())
        .filter(|d| d.only_via != Some(site.span))
        .any(|d| (kept.iter()).any(|k| may_drop(k, &d.slot, d.resets, d.deletes, |p| other(p, d))));
    (site.kept_drops.iter().enumerate())
        .filter(|(i, d)| kept.is_empty() || kept.iter().any(|k| drops_kept(k, *i, d)))
        .fold(by_calls.then_some(0), |m, (_, d)| {
            Some(m.unwrap_or(0) | d.loops)
        })
}

/// Give `site`, made from the call making an object (an awaited coroutine, an iterated
/// generator), `drops`, those of the loops around the position where its callees' bodies run,
/// and rebase its arguments' [`ArgBinding::holds_dropped`] on them. An argument may hold a drop
/// the call's own list leaves out.
pub(crate) fn rebase_drops(site: &mut CallSite, drops: Vec<KeptDrop>) {
    let bit = |i: usize| 1u64 << i.min(63);
    let made: Vec<Option<u64>> = (drops.iter())
        .map(|d| {
            (site.kept_drops.iter())
                .position(|k| k.slot == d.slot && k.resets == d.resets && k.deletes == d.deletes)
                .map(bit)
        })
        .collect();
    for bc in site.project_callees_mut().into_iter().flatten() {
        for b in bc.params.iter_mut().filter_map(|o| o.binding.as_mut()) {
            let held = b.holds_dropped;
            b.holds_dropped = (made.iter().enumerate())
                .filter(|(_, m)| m.is_none_or(|m| held & m != 0))
                .fold(0, |acc, (j, _)| acc | bit(j));
        }
    }
    site.kept_drops = drops;
}

/// Whether a drop of `dropped` (setting it to `None` or deleting it when `resets`, deleting it
/// when `deletes`) may drop what `kept` keeps. For an attribute, `same_object` says whether the
/// drop's object may be the kept one, given the parameter `kept` names it by.
fn may_drop(
    kept: &KeptSlot,
    dropped: &DroppedSlot,
    resets: bool,
    deletes: bool,
    same_object: impl FnOnce(Option<u8>) -> bool,
) -> bool {
    match (kept, dropped) {
        (KeptSlot::Cache { function }, DroppedSlot::Cache(name)) => {
            name.as_ref().is_none_or(|n| n == function)
        }
        (KeptSlot::Attr { container, .. } | KeptSlot::Global { container, .. }, _)
            if !(*container || resets) =>
        {
            false
        }
        // `None` stored in an attribute kept by its presence is there: the getter of a
        // `functools.cached_property` returns it, `hasattr` finds it.
        (KeptSlot::Attr { presence: true, .. }, DroppedSlot::Attr(_)) if !deletes => false,
        (KeptSlot::Attr { param, attr, .. }, DroppedSlot::Attr(a)) => {
            a == attr && same_object(*param)
        }
        (KeptSlot::Global { name, .. }, DroppedSlot::Global(n)) => n == name,
        (
            KeptSlot::Attr { container, .. } | KeptSlot::Global { container, .. },
            DroppedSlot::Container,
        ) => *container,
        _ => false,
    }
}

// ---------------------------------------------------------------------- lazy initialization

/// A `None` / falsy test of `obj.attr` and the block that only its "unset" outcome leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LazyInitBranch {
    /// The block ending in the test.
    pub test: BlockId,
    /// The `then` block of `if obj.attr is None:` / `== None` / `if not obj.attr:`, the `else`
    /// block of `is not None` / `!= None` / `if obj.attr:`.
    pub init: BlockId,
    pub obj: VarId,
    pub attr: String,
    pub unset: Unset,
    /// The other tests that lead to `init` whatever the attribute is ([`StateTest::also`]).
    pub(crate) also: Vec<(VarId, Found)>,
}

/// What a test finding an attribute unset found it to be, which decides the stores that end
/// the test ([`initializes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unset {
    /// Not there (`hasattr`, `except AttributeError:`): any store sets it.
    Missing,
    /// `None`: a store of the constant `None` leaves it so.
    None,
    /// Falsy: a store of a falsy constant (`None`, `False`, `0`, `""`, an empty display) leaves
    /// it so.
    Falsy,
}

/// The lazy initialization branches of `f` for the mutation rules (`MUT101`, `MUT107`, and the
/// lazy fills of `MUT114`, `MUT202` and `MUT115`). Only a block the test alone leads to counts: an
/// `if` without `else` falls through to a block that the other branch reaches too, and a
/// branch another test also leads to (`or force`, `or self._reload`) may run again after the
/// attribute is set, replacing what was read of it.
pub fn lazy_init_branches(shape: &FnShape<'_>) -> Vec<LazyInitBranch> {
    let mut defs: FxHashMap<VarId, &InstKind> = FxHashMap::default();
    for inst in shape.f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(d) = inst.kind.dst() {
            defs.insert(d, &inst.kind);
        }
    }
    let mut out = branches(shape, &|v| defs.get(v).copied());
    out.retain(|b| b.also.is_empty());
    out
}

pub(crate) type DefOf<'d, 'a> = &'d dyn Fn(&VarId) -> Option<&'a InstKind>;

/// [`lazy_init_branches`] with the defining instruction of every variable.
fn branches(shape: &FnShape<'_>, def: DefOf<'_, '_>) -> Vec<LazyInitBranch> {
    attr_tests(shape, def)
        .into_iter()
        .map(|t| {
            let ((obj, attr), by_presence) = t.subject;
            let unset = match t.found {
                _ if by_presence => Unset::Missing,
                Found::None => Unset::None,
                _ => Unset::Falsy,
            };
            LazyInitBranch {
                test: t.test,
                init: t.init,
                obj,
                attr,
                unset,
                also: t.also,
            }
        })
        .collect()
}

/// The branches that find an attribute unset (`obj`, `attr`), with whether the test was of its
/// presence: a `None` or falsy test of `obj.attr`, of `getattr(obj, "attr", ...)`, or of
/// `hasattr(obj, "attr")`, and the `except AttributeError:` clause of a `try` whose body reads
/// `obj.attr`.
fn attr_tests(shape: &FnShape<'_>, def: DefOf<'_, '_>) -> Vec<StateTest<((VarId, String), bool)>> {
    let tested_attr = |v: &VarId| match def(&shape.copy_root(*v))? {
        InstKind::AttrLoad { obj, attr, .. } => Some(((*obj, attr.clone()), false)),
        InstKind::Call {
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty()
            && matches!(
                (callee.as_str(), args.len()),
                ("hasattr", 2) | ("getattr", 2 | 3)
            ) =>
        {
            let named = (args[0], shape.str_const(args[1])?.to_owned());
            Some((named, callee == "hasattr"))
        }
        _ => None,
    };
    let mut tests = unset_branches(shape, def, tested_attr);
    tests.extend(attribute_error_clauses(shape));
    tests
}

/// The `except AttributeError:` clauses that take no other type, of a `try` whose body can raise
/// into them only from its one attribute read `obj.attr` ([`sole_raiser_clauses`]), each finding
/// `obj.attr` unset (`try: return self._x`). A call, another attribute read or a subscript in the
/// body may raise one on every call, also after the attribute is set
/// (`try: self._x.ping(); return self._x`).
fn attribute_error_clauses(shape: &FnShape<'_>) -> Vec<StateTest<((VarId, String), bool)>> {
    let read = |kind: &InstKind| match kind {
        InstKind::AttrLoad { obj, attr, .. } => Some((*obj, attr.clone())),
        _ => None,
    };
    let names = ["AttributeError"];
    let clauses = sole_raiser_clauses(
        shape.f,
        "guards::attribute_error_clauses",
        &names,
        read,
        |_, _| false,
    );
    (clauses.into_iter())
        .map(|(test, init, subject)| StateTest {
            test,
            init,
            subject: (subject, true),
            found: Found::None,
            also: Vec::new(),
        })
        .collect()
}

/// The clauses [`catching_clauses`] finds for `names` that take no other type, of a `try` whose
/// body can raise one of `names` into them from one instruction only: the one `raiser` picks
/// (what it returns for it, with the clause's test block and handler). The body's other instructions load
/// constants, copies, names and globals other than lazy imports, or are ones `also` allows beside
/// that one, and no block of the body ends in a `raise`. Reaching the handler then shows that
/// the one instruction raised. A clause that takes another type (`except (KeyError, NameError):`)
/// also runs for a name the body loads that is not bound.
fn sole_raiser_clauses<R>(
    f: &IrFunction,
    owner: &'static str,
    names: &[&str],
    raiser: impl Fn(&InstKind) -> Option<R>,
    also: impl Fn(&R, &InstKind) -> bool,
) -> Vec<(BlockId, BlockId, R)> {
    let mut out = Vec::new();
    for (clause, body) in catching_clauses(f, owner, names) {
        if !clause.names_only(names)
            || (body.iter()).any(|b| matches!(f.block(*b).terminator, Terminator::Raise(_)))
        {
            continue;
        }
        let insts: Vec<&InstKind> = (body.iter())
            .flat_map(|b| &f.block(*b).insts)
            .map(|i| &i.kind)
            .collect();
        let mut raisers = insts.iter().filter_map(|kind| raiser(kind));
        let (Some(sole), None) = (raisers.next(), raisers.next()) else {
            continue;
        };
        let raises_none = |kind: &&InstKind| match kind {
            InstKind::Const { .. }
            | InstKind::Copy { .. }
            | InstKind::LoadName { .. }
            | InstKind::LoadDeref { .. }
            | InstKind::LoadCell { .. } => true,
            InstKind::LoadGlobal { is_lazy_import, .. } => !is_lazy_import,
            _ => raiser(kind).is_some() || also(&sole, kind),
        };
        if insts.iter().all(raises_none) {
            out.push((clause.test, clause.body, sole));
        }
    }
    out.sort_by_key(|(test, init, _)| (*test, *init));
    out
}

/// For each `try` of `f`, the first clause written with one of the builtin exceptions `names`
/// ([`Clause::names_any`]), with the blocks of the `try`'s body. Each `try`'s clauses are walked
/// once, from the block its body raises into. Past the function's budget none is recognized:
/// which ones fit would depend on the order of the trys.
fn catching_clauses<'f>(
    f: &'f IrFunction,
    owner: &'static str,
    names: &[&str],
) -> Vec<(Clause<'f>, Vec<BlockId>)> {
    let mut bodies: FxHashMap<BlockId, Vec<BlockId>> = FxHashMap::default();
    for b in &f.blocks {
        if let Some(t) = b.exc_target {
            bodies.entry(t).or_default().push(b.id);
        }
    }
    let budget = Budget::of_function(owner, f);
    let clauses: Answer<Vec<_>> = bodies
        .into_iter()
        .map(|(dispatch, body)| {
            catching_clause(f, dispatch, names, &budget).map(|c| c.map(|c| (c, body)))
        })
        .collect();
    clauses
        .open_means(Vec::new())
        .into_iter()
        .flatten()
        .collect()
}

/// The first clause of the `try` whose body raises into `dispatch` written with one of the
/// builtin exceptions `names`. Each clause tests its types and falls through to the next one's
/// test; a test whose branch catches nothing, or a bare `except`, ends the clauses.
fn catching_clause<'f>(
    f: &'f IrFunction,
    dispatch: BlockId,
    names: &[&str],
    budget: &Budget,
) -> Answer<Option<Clause<'f>>> {
    let test = |clause: BlockId| match f.block(clause).terminator {
        Terminator::Branch {
            then_bb, else_bb, ..
        } => Some((then_bb, else_bb)),
        _ => None,
    };
    reach(
        budget,
        [dispatch],
        |clause, next| next.extend(test(clause).map(|(_, otherwise)| otherwise)),
        |clause| match test(clause).and_then(|(handler, _)| Clause::at(f, clause, handler)) {
            Some(c) if c.names_any(names) => Visit::Stop(c),
            Some(c) if c.written().is_some() => Visit::Expand,
            _ => Visit::Prune,
        },
    )
}

/// The attribute an instruction binds by a constant name: `obj.attr = v`,
/// `setattr(obj, "attr", v)`, `object.__setattr__(obj, "attr", v)`, or
/// `obj.__setattr__("attr", v)`.
pub(crate) fn stored_attr<'f>(
    shape: &FnShape<'f>,
    kind: &'f InstKind,
) -> Option<(VarId, &'f str, VarId)> {
    let (obj, name, value) = match kind {
        InstKind::AttrStore { obj, attr, value } => return Some((*obj, attr.as_str(), *value)),
        InstKind::Call {
            callee,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() && callee == "setattr" && args.len() == 3 => {
            (args[0], args[1], args[2])
        }
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if kwargs.is_empty() && method == "__setattr__" && matches!(args.len(), 2 | 3) => {
            // Unbound (`object.__setattr__(obj, name, v)`) or bound (`obj.__setattr__(name, v)`).
            let bound = args.len() == 2;
            (
                if bound { *recv } else { args[0] },
                args[usize::from(!bound)],
                args[args.len() - 1],
            )
        }
        _ => return None,
    };
    Some((obj, shape.str_const(name)?, value))
}

/// What a branch of a `None` or truthiness test finds the tested value to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    /// The `then` block of `is None` / `== None`, the `else` block of `is not None` / `!= None`.
    None,
    /// The `then` block of `if not x:`, the `else` block of `if x:`.
    Falsy,
    /// The other blocks of these tests.
    NotNone,
    Truthy,
}

impl Found {
    /// Not set yet: what a lazy initialization runs on.
    fn unset(self) -> bool {
        matches!(self, Self::None | Self::Falsy)
    }

    /// Whether the constant `c` takes this branch of the test.
    fn takes(self, c: ConstArg) -> bool {
        match self {
            Self::None | Self::NotNone => (c.class == ConstClass::None) == (self == Self::None),
            Self::Falsy | Self::Truthy => c.truthy == Some(self == Self::Truthy),
        }
    }

    /// Whether the constant `c` takes the test's other branch.
    fn excluded_by(self, c: ConstArg) -> bool {
        match self {
            Self::None => c.class != ConstClass::None,
            Self::NotNone => c.class == ConstClass::None,
            Self::Falsy => c.truthy == Some(true),
            Self::Truthy => c.truthy == Some(false),
        }
    }
}

/// Whether the value `v` a phi of the block `to` takes from its predecessor `pred` comes from a
/// test of `v` itself finding it set, truthy or not `None`: on the edge from `pred`, or, when
/// `pred` has one predecessor and only jumps on, on the edge into `pred` (`v or {}`, `v if v is
/// not None else {}`, the fall-through past `if v is None: v = {}` or `if not v: v = {}`).
pub(crate) fn tested_set_on(shape: &FnShape<'_>, pred: BlockId, to: BlockId, v: VarId) -> bool {
    let f = shape.f;
    let (from, into) = match (&f.block(pred).terminator, shape.preds(pred)) {
        (Terminator::Jump(_), [from]) => (*from, pred),
        _ => (pred, to),
    };
    let Terminator::Branch {
        cond,
        then_bb,
        else_bb,
    } = &f.block(from).terminator
    else {
        return false;
    };
    let taken_then = *then_bb == into && *else_bb != into;
    let taken_else = *else_bb == into && *then_bb != into;
    let root = shape.copy_root(v);
    let same = |x: &VarId| shape.copy_root(*x) == root;
    let def = |x: &VarId| shape.inst(shape.copy_root(*x)).map(|i| &i.kind);
    let none = |x: &VarId| crate::guarded::is_none(shape, *x);
    match def(cond) {
        _ if same(cond) => taken_then,
        Some(InstKind::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        }) if same(operand) => taken_else,
        Some(InstKind::Compare { op, lhs, rhs, .. })
            if (same(lhs) && none(rhs)) || (same(rhs) && none(lhs)) =>
        {
            let negated = matches!(op, CompareOpKind::IsNot | CompareOpKind::NotEq);
            let plain = matches!(op, CompareOpKind::Is | CompareOpKind::Eq);
            (negated && taken_then) || (plain && taken_else)
        }
        _ => false,
    }
}

/// One branch of a `None` or truthiness test of what `subject` takes from the tested value.
pub(crate) struct StateTest<S> {
    /// The block ending in the test.
    pub(crate) test: BlockId,
    /// A block only this branch of the test leads to.
    pub(crate) init: BlockId,
    pub(crate) subject: S,
    found: Found,
    /// The other ways the branch is taken, where the condition also tests other values (`if
    /// x is None or force:`, `if x and not force:`): each a test of one value ([`Found`]) that
    /// leads to `init` whatever the subject is.
    pub(crate) also: Vec<(VarId, Found)>,
}

impl<S> StateTest<S> {
    /// Only the test of the subject leads to `init`.
    pub(crate) fn alone(&self) -> bool {
        self.also.is_empty()
    }
}

/// The branches of [`state_tests`] that find the tested value unset (`None` or falsy).
pub(crate) fn unset_branches<S: Clone + PartialEq>(
    shape: &FnShape<'_>,
    def: DefOf<'_, '_>,
    subject: impl Fn(&VarId) -> Option<S>,
) -> Vec<StateTest<S>> {
    let mut found = state_tests(shape, def, subject);
    found.retain(|t| t.found.unset());
    found
}

/// The most tests of single values a branch condition is read as ([`condition_tests`]): past
/// it, only a direct test of the subject counts.
const MAX_CONDITION_TESTS: usize = 8;

/// The tests [`condition_tests`] reads the values a value takes its truthiness from as.
#[derive(Clone, Default, PartialEq)]
struct Alternatives {
    tests: Vec<(VarId, Found)>,
    /// A constant takes the branch whatever the other values are, or the tests are more than
    /// [`MAX_CONDITION_TESTS`].
    any: bool,
}

impl Join for Alternatives {
    fn join(&mut self, other: &Self) -> bool {
        let before = (self.any, self.tests.len());
        for t in &other.tests {
            if !self.tests.contains(t) {
                self.tests.push(*t);
            }
        }
        self.any |= other.any || self.tests.len() > MAX_CONDITION_TESTS;
        if self.any {
            self.tests.clear();
        }
        (self.any, self.tests.len()) != before
    }

    fn weight(&self) -> usize {
        1 + self.tests.len()
    }
}

/// How [`condition_tests`] reads one value of a branch condition.
enum Reading {
    /// A test of one value.
    Test(VarId, Found),
    /// The values it takes its truthiness from, each with the truthiness it needs there.
    Through(Vec<(VarId, bool)>),
    /// A constant without the truthiness the branch needs.
    Never,
    /// A constant with it, or one of unknown truthiness: the branch is taken whatever the
    /// other values are.
    Always,
}

/// The tests of single values one of which holds wherever the value `cond` has the truthiness
/// it names: a `None` test of a value, or the truthiness of a value `whole` takes as tested
/// itself or that is no `not`, copy, `None` comparison or phi. A phi has the value of the edge
/// taken, and the edge on which an `and` / `or` operand short-circuits fixes that operand's
/// truthiness, so the alternatives are those of its incoming values (the operands before the
/// last one are not required to hold: more alternatives, never fewer). A constant decides its
/// own. `None` when a constant makes the outcome hold whatever the other values are, or past
/// [`MAX_CONDITION_TESTS`] or the budget. The alternatives of each value are kept in
/// `read_before`, so the conditions of one function read each value once.
fn condition_tests(
    shape: &FnShape<'_>,
    def: DefOf<'_, '_>,
    phis: &FxHashMap<VarId, (BlockId, &PhiNode)>,
    whole: &dyn Fn(&VarId) -> bool,
    read_before: &Closure<(VarId, bool), Alternatives>,
    budget: &Budget,
    cond: (VarId, bool),
) -> Option<Vec<(VarId, Found)>> {
    let is_none = |v: &VarId| {
        matches!(
            def(&shape.copy_root(*v)),
            Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            })
        )
    };
    let read = |(v, holds): (VarId, bool)| {
        if whole(&v) {
            return Reading::Test(v, if holds { Found::Truthy } else { Found::Falsy });
        }
        match def(&v) {
            Some(InstKind::Copy { src, .. }) => Reading::Through(vec![(*src, holds)]),
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => Reading::Through(vec![(*operand, !holds)]),
            Some(InstKind::Compare {
                op:
                    op @ (CompareOpKind::Is
                    | CompareOpKind::Eq
                    | CompareOpKind::IsNot
                    | CompareOpKind::NotEq),
                lhs,
                rhs,
                ..
            }) if is_none(lhs) || is_none(rhs) => {
                let side = if is_none(rhs) { *lhs } else { *rhs };
                let none = matches!(op, CompareOpKind::Is | CompareOpKind::Eq) == holds;
                Reading::Test(side, if none { Found::None } else { Found::NotNone })
            }
            Some(InstKind::Const { literal, .. }) => {
                match ConstArg::of_literal(literal).and_then(|c| c.truthy) {
                    Some(t) if t != holds => Reading::Never,
                    _ => Reading::Always,
                }
            }
            _ => match phis.get(&v) {
                Some((block, phi)) => Reading::Through(
                    (phi.incoming.iter())
                        .filter(|(pred, w)| match &shape.f.block(*pred).terminator {
                            Terminator::Branch {
                                cond,
                                then_bb,
                                else_bb,
                            } if shape.copy_root(*cond) == shape.copy_root(*w)
                                && (then_bb == block) != (else_bb == block) =>
                            {
                                (then_bb == block) == holds
                            }
                            _ => true,
                        })
                        .map(|(_, w)| (*w, holds))
                        .collect(),
                ),
                None => Reading::Test(v, if holds { Found::Truthy } else { Found::Falsy }),
            },
        }
    };
    let own = |at| match read(at) {
        Reading::Test(v, found) => Alternatives {
            tests: vec![(v, found)],
            any: false,
        },
        Reading::Through(_) | Reading::Never => Alternatives::default(),
        Reading::Always => Alternatives {
            tests: Vec::new(),
            any: true,
        },
    };
    let next = |at, on: &mut Vec<(VarId, bool)>| {
        if let Reading::Through(through) = read(at) {
            on.extend(through);
        }
    };
    match read_before.ask(budget, cond, own, next) {
        Answer::Known(found) if !found.any => Some(found.tests.clone()),
        _ => None,
    }
}

/// The branches of the `None` and truthiness tests of what `subject` takes from the tested
/// value, each with the block only it leads to: an `if` without `else` falls through to a
/// block the other branch reaches too, which does not count. A condition testing other values
/// as well (`and` / `or`, [`condition_tests`]) is a test of the subject on a branch when it
/// tests the subject once there, or more than once and every test finds it unset, and the other
/// tests are [`StateTest::also`].
fn state_tests<S: Clone + PartialEq>(
    shape: &FnShape<'_>,
    def: DefOf<'_, '_>,
    subject: impl Fn(&VarId) -> Option<S>,
) -> Vec<StateTest<S>> {
    let f = shape.f;
    let whole = |v: &VarId| subject(v).is_some();
    let budget = Budget::of_function("lazy tests", f);
    // A condition tests the subject only where its reading reaches a value the subject takes:
    // the branches whose condition is such a value or reads one through a copy, a `not`, a
    // comparison or a phi. The others are not read (most functions test no subject at all).
    let mut tested: FxHashSet<BlockId> = FxHashSet::default();
    let starts = (0..f.var_names.len()).map(|i| VarId(i as u32));
    let follow = |v: VarId, out: &mut Vec<VarId>| {
        for r in shape.readers(v) {
            match *r {
                Use::Phi(b, i) => out.push(f.block(b).phis[i as usize].dst),
                Use::Inst(b, i) => {
                    let inst = &f.block(b).insts[i as usize];
                    let read = match &inst.kind {
                        InstKind::Copy { .. } => true,
                        InstKind::UnaryOp { op, .. } => *op == UnaryOpKind::Not,
                        InstKind::Compare { op, .. } => matches!(
                            op,
                            CompareOpKind::Is
                                | CompareOpKind::Eq
                                | CompareOpKind::IsNot
                                | CompareOpKind::NotEq
                        ),
                        _ => false,
                    };
                    out.extend(inst.kind.dst().filter(|_| read));
                }
                Use::Terminator(b) => {
                    tested.insert(b);
                }
            }
        }
    };
    let reached = reach(&budget, starts.filter(whole), follow, |_| {
        Visit::<()>::Expand
    });
    if !matches!(reached, Answer::Known(_)) || tested.is_empty() {
        return Vec::new();
    }
    let phis: FxHashMap<VarId, (BlockId, &PhiNode)> = (f.blocks.iter())
        .flat_map(|bb| bb.phis.iter().map(move |phi| (phi.dst, (bb.id, phi))))
        .collect();
    let read_before = Closure::new();
    let mut found = Vec::new();
    for bb in &f.blocks {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &bb.terminator
        else {
            continue;
        };
        if !tested.contains(&bb.id) {
            continue;
        }
        for (init, holds) in [(*then_bb, true), (*else_bb, false)] {
            if shape.preds(init) != [bb.id] {
                continue;
            }
            let read = (*cond, holds);
            let Some(tests) =
                condition_tests(shape, def, &phis, &whole, &read_before, &budget, read)
            else {
                continue;
            };
            let mut subjects: Vec<S> = Vec::new();
            for s in tests.iter().filter_map(|(v, _)| subject(v)) {
                if !subjects.contains(&s) {
                    subjects.push(s);
                }
            }
            let found_on = |s: &S| {
                let founds: Vec<Found> = (tests.iter())
                    .filter(|(v, _)| subject(v).as_ref() == Some(s))
                    .map(|&(_, found)| found)
                    .collect();
                match founds[..] {
                    [one] => Some(one),
                    // Tested more than once (`x is None or not x`): the branch is taken where
                    // one of them finds it unset, so where it is falsy (`None` is falsy).
                    _ => founds.iter().all(|f| f.unset()).then_some(Found::Falsy),
                }
            };
            let tested = subjects
                .into_iter()
                .filter_map(|s| Some((found_on(&s)?, s)));
            for (found_there, s) in tested {
                let also = (tests.iter())
                    .filter(|(v, _)| subject(v).is_none_or(|t| t != s))
                    .copied()
                    .collect();
                found.push(StateTest {
                    test: bb.id,
                    init,
                    subject: s,
                    found: found_there,
                    also,
                });
            }
        }
    }
    found
}

/// A lazy initialization region of an effect site: the blocks `init` dominates, when every path
/// from it back to the test sets what the test reads (and, for an attribute, every path to a
/// normal return).
struct LazyRegion {
    test: BlockId,
    initialized: Initialized,
    /// Parameters the object comes from; `None` when it may be one the function constructs
    /// (initialized on every call), or for a local variable.
    root: Option<u64>,
    /// Membership by block id.
    blocks: Vec<bool>,
    /// Where the branch runs although what it sets is set ([`forced`]): never for a test of
    /// the state alone.
    forced: MayGiven,
}

/// What a lazy initialization leaves set.
enum Initialized {
    /// An attribute of this object: set once per object, across the loops that do not
    /// construct it. Kept by its presence when the test finds it missing
    /// ([`KeptSlot::Attr::presence`]).
    Attr(VarId, String, bool),
    /// A module global (`global _client`): set once per process.
    Global(String),
    /// An item of a container ([`keyed_regions`](LocalGuards::keyed_regions)): kept once per
    /// object holding the container (none for a module global) and key, across the loops that
    /// construct neither.
    Keyed { container: Container, key: VarId },
    /// A local variable: set once per run of each of these loops ([`loop_bit`]), which carry
    /// it from one iteration to the next.
    Local(u64),
}

/// The cells the lazy initializations of one function may take: a block of a region's
/// membership, a block or a value the walks that recognize them pass. A multiple of the
/// function's source size, as the Soundness lane's proof state; past it, none of the function's
/// lazy initializations is recognized, so its effects count as unguarded by them.
const REGION_CELLS_PER_SOURCE_BYTE: usize = 8;
const MIN_REGION_CELLS: usize = 4096;
const MAX_REGION_CELLS: usize = 250_000;

/// The cells left of a function's budget ([`REGION_CELLS_PER_SOURCE_BYTE`]); `None` once a
/// walk needed more.
pub(crate) struct Cells(Option<usize>);

impl Cells {
    pub(crate) fn of(f: &IrFunction) -> Self {
        let source_bytes = f.span.end.saturating_sub(f.span.start) as usize;
        Self(Some(
            (source_bytes * REGION_CELLS_PER_SOURCE_BYTE).clamp(MIN_REGION_CELLS, MAX_REGION_CELLS),
        ))
    }

    /// Take `n` cells; `false` once the budget is spent.
    pub(crate) fn take(&mut self, n: usize) -> bool {
        self.0 = self.0.and_then(|left| left.checked_sub(n));
        self.0.is_some()
    }

    pub(crate) fn spent(&self) -> bool {
        self.0.is_none()
    }
}

/// The blocks and values of every assignment of each module global in the function.
fn global_stores(f: &IrFunction) -> FxHashMap<&str, Vec<(BlockId, VarId)>> {
    let mut out: FxHashMap<&str, Vec<(BlockId, VarId)>> = FxHashMap::default();
    for bb in &f.blocks {
        for inst in &bb.insts {
            if let InstKind::StoreGlobal { name, value } = &inst.kind {
                out.entry(name.as_str()).or_default().push((bb.id, *value));
            }
        }
    }
    out
}

// ------------------------------------------------------------------------- the local facts

/// Where an object may come from: parameters (bits) and objects the function constructs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Derived {
    params: u64,
    fresh: bool,
}

impl Derived {
    /// What an object whose origin the walks did not decide may come from: any parameter, or an
    /// object the function constructs.
    const ANY: Self = Self {
        params: u64::MAX,
        fresh: true,
    };
}

/// Visit the values `v` comes from, for [`Derived`]: the sources of its instruction, or the
/// inputs of its phi.
fn for_each_origin(cx: &GuardInputs<'_, '_>, v: VarId, mut visit: impl FnMut(VarId)) {
    match cx.def(v) {
        Some(def) => for_each_source(def, visit),
        None => {
            if let Some((_, phi)) = cx.phi(v) {
                phi.incoming.iter().for_each(|(_, w)| visit(*w));
            }
        }
    }
}

/// Visit the values an instruction's result comes from, for [`Derived`]: what it reads, calls,
/// or iterates (`obj.attr`, `obj[k]`, `obj.m(a)`, `f(a)`, iterators, `with`, `await`).
fn for_each_source(kind: &InstKind, mut visit: impl FnMut(VarId)) {
    match kind {
        InstKind::Copy { src: v, .. }
        | InstKind::AttrLoad { obj: v, .. }
        | InstKind::SubscriptLoad { obj: v, .. }
        | InstKind::MakeIter { iterable: v, .. }
        | InstKind::IterNext { iter: v, .. }
        | InstKind::EnterWith { mgr: v, .. }
        | InstKind::Await { value: v, .. }
        | InstKind::YieldFrom { value: v, .. } => visit(*v),
        InstKind::Call { .. } | InstKind::MethodCall { .. } => {
            kind.operands().into_iter().for_each(visit);
        }
        _ => {}
    }
}

/// Methods that add items to or remove them from the builtin container they are called on,
/// and so change its truthiness.
pub(crate) const CHANGING_METHODS: &[&str] = &[
    "__delitem__",
    "__setitem__",
    "add",
    "append",
    "appendleft",
    "clear",
    "difference_update",
    "discard",
    "extend",
    "extendleft",
    "insert",
    "intersection_update",
    "pop",
    "popitem",
    "popleft",
    "remove",
    "setdefault",
    "symmetric_difference_update",
    "update",
];

/// The inputs the guard analysis of one function reads (owned by the summary extractor).
pub(crate) struct GuardInputs<'f, 'a> {
    pub f: &'a IrFunction,
    /// The module of the function, whose globals it stores.
    pub module: &'f str,
    pub shape: &'f FnShape<'a>,
    pub defs: &'f FxHashMap<VarId, &'a Inst>,
    pub uses: &'f FxHashMap<VarId, Vec<&'a InstKind>>,
    pub types: &'f FxHashMap<VarId, Val>,
    /// The classes each `isinstance` check names, by its second argument.
    pub isinstance_classes: &'f FxHashMap<VarId, Vec<String>>,
    /// Parameter `i` itself (`None`) or a path through its attributes.
    pub param_alias: &'f FxHashMap<VarId, (u8, Option<String>)>,
    /// One-level slots of parameters (`p.a`, `p["k"]`).
    pub param_slot_alias: &'f FxHashMap<VarId, (u8, Slot)>,
    /// Attributes the function assigns or deletes on any object.
    pub stored_attrs: &'f [&'a str],
    /// The inputs (`(param, attr)`) whose object the function changes in place somewhere.
    pub changed_inputs: &'f FxHashSet<(u8, Option<String>)>,
    /// The variables read from their cell that nested scopes store in only through calls of
    /// functions this one makes, with the values holding those functions.
    pub cell_stores: &'f FxHashMap<&'a str, Vec<VarId>>,
    /// Instances the function constructs (copies and agreeing phis included).
    pub fresh: &'f FxHashSet<VarId>,
    /// The block and phi defining each phi variable (built on first use).
    pub phis: &'f OnceCell<FxHashMap<VarId, (BlockId, &'a PhiNode)>>,
    /// The catalog, for the awaits that finish a future (`EcosystemEntry::done_when_awaited`).
    pub kb: &'a EffectiveEcosystemKb,
    /// The project the names those awaits call resolve in ([`ProjectDecls::catalog`]).
    pub project: &'a ProjectDecls,
    /// The class each call's result has exactly, by the return facts of the project functions
    /// the call runs ([`crate::resolver::ReturnFact::class`]).
    pub call_classes: &'f FxHashMap<VarId, ConstClass>,
}

/// The guards of one function's own effect sites and call sites, computed on first use.
#[derive(Default)]
pub(crate) struct LocalGuards {
    facts: OnceCell<LocalFacts>,
    /// Per block, the nearest block dominating it (itself included) at whose entry at most
    /// [`crate::MAX_GIVEN_TESTS`] tests of parameters themselves hold
    /// ([`Self::outer_param_facts_at`]).
    within_given_tests: OnceCell<Vec<Option<BlockId>>>,
    regions: OnceCell<Vec<LazyRegion>>,
    /// The drops of what a cache or a lazy initialization may keep ([`Self::function_drops`]).
    dropping: OnceCell<Vec<(BlockId, usize, SlotDrop)>>,
    /// Where the function may set again what a drop dropped ([`Setters`]).
    setters: OnceCell<Setters>,
    /// The blocks from whose start some normal way reaches a return, one that passes a call, and
    /// one that passes a call or a store ([`Self::ahead_of`], [`Self::setters_ahead_of`]).
    returns_ahead: OnceCell<Option<FxHashSet<BlockId>>>,
    calls_ahead: OnceCell<Option<FxHashSet<BlockId>>>,
    setters_ahead: OnceCell<Option<FxHashSet<BlockId>>>,
    /// The steps of the walks of [`Self::ahead_of`].
    lasting: OnceCell<Budget>,
    classes: OnceCell<Classes>,
    /// The steps of the walks over values (`origins`, `fresh_in_loops`). The lazy
    /// initializations spend their own [`Cells`].
    walks: OnceCell<Budget>,
    /// [`Derived`] of every value asked, as parameter bits and the fresh flag.
    origins: Closure<VarId, (Or, bool)>,
    /// Per loop (by header) and value defined in it, whether the value may come from an object
    /// constructed inside the loop.
    fresh_in_loops: Closure<(BlockId, VarId), bool>,
}

/// The input tests of a function and the ones holding at the entry of each block (they hold
/// throughout it); `entry` is empty when the function tests no input.
#[derive(Default)]
struct LocalFacts {
    tests: Vec<(GuardSubject, GuardTest)>,
    entry: Vec<Vec<(u32, bool)>>,
    /// The atom of each future a done fact is about.
    futures: FxHashMap<FutureKey, u32>,
    /// Where each future is first seen finish in a block: the position of the first `await`.
    awaited: FxHashMap<(FutureKey, BlockId), usize>,
    /// The facts at the entry of each block, for the futures (empty without any).
    finished: Vec<FactSet>,
}

impl LocalGuards {
    fn classes(&self, cx: &GuardInputs<'_, '_>) -> &Classes {
        self.classes.get_or_init(|| known_classes(cx))
    }

    fn regions(&self, cx: &GuardInputs<'_, '_>) -> &[LazyRegion] {
        self.regions.get_or_init(|| {
            let mut cells = Cells::of(cx.f);
            let classes = self.classes(cx);
            let mut regions = self.attr_regions(cx, &mut cells);
            let globals = global_regions(cx, classes, &mut cells);
            let keyed = self.keyed_regions(cx, [&regions, &globals], &mut cells);
            regions.extend(keyed);
            regions.extend(globals);
            regions.extend(local_regions(cx, classes, &mut cells));
            // Which ones would fit depends on the order of the blocks: none is kept.
            if cells.spent() {
                regions.clear();
            }
            regions
        })
    }

    /// The input guards at the entry of `bb`; they hold throughout it, as no fact is killed.
    pub(crate) fn facts_at(&self, cx: &GuardInputs<'_, '_>, bb: BlockId) -> Vec<InputGuard> {
        let facts = self.facts.get_or_init(|| Facts::run(cx, self.classes(cx)));
        let Some(entry) = facts.entry.get(bb.0 as usize) else {
            return Vec::new();
        };
        entry
            .iter()
            .map(|&(i, holds)| {
                let (subject, test) = facts.tests[i as usize].clone();
                InputGuard {
                    subject,
                    test,
                    holds,
                }
            })
            .collect()
    }

    /// The tests of parameters themselves ([`Self::facts_at`] without tests of attributes)
    /// holding at the entry of `bb`, at most [`crate::MAX_GIVEN_TESTS`] of them: past that many,
    /// the ones holding at the nearest dominator of `bb` where no more do, which are the tests of
    /// the outermost branches around it. Every path to `bb` runs through that dominator, and no
    /// fact is killed, so they hold at `bb` too. A fact arising only where all the tests at `bb`
    /// pass arises where these pass, so leaving out the inner ones only widens where it may.
    pub(crate) fn outer_param_facts_at(
        &self,
        cx: &GuardInputs<'_, '_>,
        bb: BlockId,
    ) -> Vec<InputGuard> {
        let facts = self.facts.get_or_init(|| Facts::run(cx, self.classes(cx)));
        let of_params = |b: BlockId| {
            (facts.entry.get(b.0 as usize).into_iter().flatten())
                .filter(|(i, _)| facts.tests[*i as usize].0.attr.is_none())
        };
        let within = if of_params(bb).count() <= crate::MAX_GIVEN_TESTS {
            Some(bb)
        } else {
            self.within_given_tests.get_or_init(|| {
                let tree = cx.shape.dominators();
                let mut within = vec![None; cx.f.blocks.len()];
                // A dominator comes before the blocks it dominates in reverse postorder.
                for &b in cx.shape.rpo() {
                    within[b.0 as usize] = if of_params(b).count() <= crate::MAX_GIVEN_TESTS {
                        Some(b)
                    } else {
                        tree.strict_dominator(b).and_then(|d| within[d.0 as usize])
                    };
                }
                within
            })[bb.0 as usize]
        };
        (within.into_iter())
            .flat_map(of_params)
            .map(|&(i, holds)| {
                let (subject, test) = facts.tests[i as usize].clone();
                InputGuard {
                    subject,
                    test,
                    holds,
                }
            })
            .collect()
    }

    /// Whether the future `recv` is known done before instruction `index` of block `bb`: on
    /// every path there, `f.done()` was true or `await asyncio.wrap_future(f)` returned.
    pub(crate) fn finished_at(
        &self,
        cx: &GuardInputs<'_, '_>,
        bb: BlockId,
        index: usize,
        recv: VarId,
    ) -> bool {
        let key = future_key(cx, recv);
        let facts = self.facts.get_or_init(|| Facts::run(cx, self.classes(cx)));
        let earlier_here = facts
            .awaited
            .get(&(key.clone(), bb))
            .is_some_and(|&first| first < index);
        earlier_here
            || facts.futures.get(&key).is_some_and(|&atom| {
                facts
                    .finished
                    .get(bb.0 as usize)
                    .is_some_and(|set| set & fact(atom, true) != 0)
            })
    }

    /// The lazy initialization `bb` runs in (`EffectGuards::once_per`), with where it runs on
    /// every call all the same (`EffectGuards::forced`): one no parameter forces first, then
    /// objects that come from fewer parameters.
    pub(crate) fn once_per_at(
        &self,
        cx: &GuardInputs<'_, '_>,
        bb: BlockId,
    ) -> Option<(u64, MayGiven)> {
        self.regions(cx)
            .iter()
            .filter(|r| r.blocks[bb.0 as usize])
            .filter_map(|r| Some((r.root?, &r.forced)))
            .min_by_key(|(m, forced)| (!forced.never(), m.count_ones(), *m))
            .map(|(m, forced)| (m, forced.clone()))
    }

    /// `CallSite::kept` for a site in block `bb`: what the lazy initializations around it keep.
    pub(crate) fn kept_at(&self, cx: &GuardInputs<'_, '_>, bb: BlockId) -> Vec<KeptSlot> {
        let attr_of = |obj: VarId, attr: &str, container: bool, presence: bool| {
            let params = self.derived(cx, obj).open_means(Derived::ANY).params;
            let own = cx.param_index(cx.shape.copy_root(obj));
            let slot = |param: Option<u8>| KeptSlot::Attr {
                param,
                attr: attr.to_owned(),
                container,
                direct: !container && param.is_some_and(|p| own == Some(usize::from(p))),
                presence,
            };
            if params == 0 {
                return vec![slot(None)];
            }
            (0..64u8)
                .filter(|q| params & (1u64 << q) != 0)
                .map(|q| slot(Some(q)))
                .collect()
        };
        let mut out: Vec<KeptSlot> = (self.regions(cx).iter())
            .filter(|r| r.blocks[bb.0 as usize] && r.root.is_some())
            .filter_map(|r| region_slot(&r.initialized, cx))
            .flat_map(|(slot, obj)| match (slot, obj) {
                (
                    KeptSlot::Attr {
                        attr,
                        container,
                        presence,
                        ..
                    },
                    Some(obj),
                ) => attr_of(obj, &attr, container, presence),
                (slot, _) => vec![slot],
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// `CallSite::caught_in_loops` for a site in block `bb`, inside `loops`: those that go round
    /// from the handler an exception of the site reaches. heki does not know which exceptions a
    /// body raises, so any handler may catch it. A `with` statement's exit ([`with_exit`]) is
    /// passed by: heki takes the managers' `__exit__` to raise it again. A loop whose walk is
    /// open may go round from the handler: the call counts as running again there.
    pub(crate) fn caught_in_loops(
        &self,
        cx: &GuardInputs<'_, '_>,
        bb: BlockId,
        loops: &[&NaturalLoop],
    ) -> u64 {
        let mut handler = cx.f.block(bb).exc_target;
        while let Some(exit) = handler.and_then(|b| with_exit(cx.shape, b)) {
            handler = exit.onward;
        }
        let Some(handler) = handler.filter(|_| !loops.is_empty()) else {
            return 0;
        };
        (loops.iter())
            .filter(|lp| cx.shape.repeats(lp, handler).open_means(true))
            .fold(0, |m, lp| m | loop_bit(lp))
    }

    /// `CallSite::once_loops` for a site in block `bb`, inside `loops`.
    pub(crate) fn once_loops_at(
        &self,
        cx: &GuardInputs<'_, '_>,
        bb: BlockId,
        loops: &[&NaturalLoop],
    ) -> u64 {
        if loops.is_empty() {
            return 0;
        }
        let mut out = 0;
        // Every way on from the site leaves the loop (`break`, `return`, `raise`). A loop whose
        // walk is open may go round after the site, which then counts as running on every
        // iteration.
        for lp in loops {
            if !cx.shape.repeats(lp, bb).open_means(true) {
                out |= loop_bit(lp);
            }
        }
        // A parameter forcing the branch is the same in each iteration: the loop runs it again
        // where it holds.
        let around = |r: &&LazyRegion| r.blocks[bb.0 as usize] && r.forced.never();
        for r in self.regions(cx).iter().filter(around) {
            for lp in loops.iter().filter(|lp| cx.shape.in_body(lp, r.test)) {
                let once = match r.initialized {
                    // Once per object across `lp` only where heki shows that the loop does not
                    // construct the object: EFF102 and EFF103 count a call as running on every
                    // iteration unless heki shows that it runs once.
                    Initialized::Attr(obj, ..) => !self.fresh_in_loop(cx, obj, lp).open_means(true),
                    Initialized::Global(_) => true,
                    Initialized::Local(carried) => carried & loop_bit(lp) != 0,
                    Initialized::Keyed { ref container, key } => (container.holder().into_iter())
                        .chain([key])
                        .all(|v| !self.fresh_in_loop(cx, v, lp).open_means(true)),
                };
                if once && !self.region_dropped(cx, &r.initialized, lp, bb) {
                    out |= loop_bit(lp);
                }
            }
        }
        out
    }

    /// Whether the body of `lp` drops what the lazy initialization `kept` around the site in
    /// block `at` keeps, on a way that goes round the loop again after the drop
    /// ([`FnShape::repeats_after`]), and not [`Self::apart`] from the site: a drop every way on
    /// from which leaves the loop leaves nothing unset for a next iteration, and one on a way
    /// heki could not walk may not. A local variable the loop carries is dropped by no other
    /// statement than its own stores.
    fn region_dropped(
        &self,
        cx: &GuardInputs<'_, '_>,
        kept: &Initialized,
        lp: &NaturalLoop,
        at: BlockId,
    ) -> bool {
        let site_facts = OnceCell::new();
        (self.function_drops(cx).iter())
            .filter(|(b, i, _)| cx.shape.repeats_after(lp, *b, *i).open_means(true))
            .filter(|(_, _, d)| self.drops_kept(cx, kept, d))
            .any(|(b, _, _)| !self.apart(cx, &site_facts, at, *b))
    }

    /// Whether a drop in block `b` and the site in block `at` sit on the two arms of a test of
    /// a parameter ([`InputGuard::exclusive`]): they never run in one call, so the drop leaves
    /// nothing unset for the site. `site_facts` keeps the site's tests once read.
    fn apart(
        &self,
        cx: &GuardInputs<'_, '_>,
        site_facts: &OnceCell<Vec<InputGuard>>,
        at: BlockId,
        b: BlockId,
    ) -> bool {
        let site = site_facts.get_or_init(|| self.facts_at(cx, at));
        site.iter().any(|g| g.subject.attr.is_none())
            && InputGuard::exclusive(site, &self.facts_at(cx, b))
    }

    /// Whether a drop of `dropped` ([`Self::kept_drops_of`]) may drop what the lazy
    /// initialization `kept` keeps: for an attribute, when the drop's object may be the kept one.
    fn drops_kept(&self, cx: &GuardInputs<'_, '_>, kept: &Initialized, d: &SlotDrop) -> bool {
        region_slot(kept, cx).is_some_and(|(slot, obj)| {
            may_drop(&slot, &d.slot, d.resets, d.deletes, |_| {
                obj.zip(d.holder)
                    .is_none_or(|(o, h)| self.may_be_same(cx, h, o))
            })
        })
    }

    /// The drops `kind` makes of what a cache or a lazy initialization may keep ([`drops_of`]),
    /// each with the object whose attribute it drops. A container only the function constructs,
    /// or the dict `**kwargs` collects in each call, holds no memo kept across calls.
    fn kept_drops_of(&self, cx: &GuardInputs<'_, '_>, kind: &InstKind) -> Vec<SlotDrop> {
        let made_here = |v: VarId| {
            let collected =
                (cx.param_index(cx.shape.copy_root(v))).is_some_and(|i| cx.f.params[i].is_kwarg);
            let d = self.derived(cx, v).open_means(Derived::ANY);
            collected || d.fresh && d.params == 0
        };
        let stores = matches!(
            kind,
            InstKind::AttrStore { .. } | InstKind::StoreGlobal { .. }
        );
        let clears = matches!(kind, InstKind::MethodCall { method, .. } if method == "clear");
        let deletes = matches!(kind, InstKind::AttrDelete { .. });
        (drops_of(cx, kind).into_iter())
            .filter_map(|(slot, resets, of)| {
                let holder = match slot {
                    DroppedSlot::Attr(_) => of,
                    DroppedSlot::Container if of.is_some_and(made_here) => return None,
                    _ => None,
                };
                Some(SlotDrop {
                    to_callers: (resets || clears) && slot != DroppedSlot::Container,
                    slot,
                    resets,
                    deletes,
                    rebinds: stores && !resets,
                    holder,
                })
            })
            .collect()
    }

    /// `CallSite::kept_drops` for a site in block `at` inside `loops`: the drops of the
    /// function, one entry per slot and kind, with the loops among `loops` whose body makes it
    /// on a way that goes round the loop again after it ([`FnShape::repeats_after`]), or may
    /// where heki could not walk the loop. A drop [`Self::apart`] from the site marks no loop.
    pub(crate) fn kept_drops(
        &self,
        cx: &GuardInputs<'_, '_>,
        at: BlockId,
        loops: &[&NaturalLoop],
    ) -> Vec<KeptDrop> {
        let site_facts = OnceCell::new();
        self.kept_drops_unless(cx, |b| self.apart(cx, &site_facts, at, b), loops)
    }

    /// [`Self::kept_drops`], a drop in a block `apart` names marking no loop. Which entries
    /// there are does not depend on `apart`, so that [`ArgBinding::holds_dropped`] can name them
    /// by position.
    fn kept_drops_unless(
        &self,
        cx: &GuardInputs<'_, '_>,
        apart: impl Fn(BlockId) -> bool,
        loops: &[&NaturalLoop],
    ) -> Vec<KeptDrop> {
        let mut out: Vec<KeptDrop> = Vec::new();
        for (b, i, d) in self.function_drops(cx) {
            let round = (loops.iter())
                .filter(|lp| cx.shape.repeats_after(lp, *b, *i).open_means(true))
                .fold(0, |m, lp| m | loop_bit(lp));
            if round == 0 && d.rebinds {
                continue;
            }
            let around = if round != 0 && apart(*b) { 0 } else { round };
            match out
                .iter_mut()
                .find(|k| k.slot == d.slot && k.resets == d.resets && k.deletes == d.deletes)
            {
                Some(k) => k.loops |= around,
                None => out.push(KeptDrop {
                    loops: around,
                    resets: d.resets,
                    deletes: d.deletes,
                    slot: d.slot.clone(),
                }),
            }
        }
        out
    }

    /// `ArgBinding::holds_dropped` of the argument `var` of a call inside `loops`: the entries
    /// of [`Self::kept_drops`] whose object `var` may be.
    fn holds_dropped(&self, cx: &GuardInputs<'_, '_>, var: VarId, loops: &[&NaturalLoop]) -> u64 {
        let drops = self.kept_drops_unless(cx, |_| false, loops);
        let mut out = 0;
        for (_, _, d) in self.function_drops(cx) {
            let held = (d.holder).is_some_and(|h| self.may_be_same(cx, h, var));
            if held
                && let Some(i) = drops.iter().position(|k| {
                    k.slot == d.slot && k.resets == d.resets && k.deletes == d.deletes
                })
            {
                out |= 1u64 << i.min(63);
            }
        }
        out
    }

    /// The drops in the blocks of the function of what a cache or a lazy initialization may keep
    /// ([`Self::kept_drops_of`]), each with its block and instruction, computed on first use.
    fn function_drops(&self, cx: &GuardInputs<'_, '_>) -> &[(BlockId, usize, SlotDrop)] {
        self.dropping.get_or_init(|| {
            (cx.f.blocks.iter())
                .flat_map(|b| {
                    (b.insts.iter().enumerate()).flat_map(move |(i, inst)| {
                        (self.kept_drops_of(cx, &inst.kind).into_iter()).map(move |d| (b.id, i, d))
                    })
                })
                .collect()
        })
    }

    /// [`Setters`] of the function, computed on first use: one pass over its instructions.
    fn setters(&self, cx: &GuardInputs<'_, '_>) -> &Setters {
        self.setters.get_or_init(|| {
            let mut out = Setters::default();
            for bb in &cx.f.blocks {
                if let Some(i) = bb.insts.iter().rposition(|i| cx.may_call(&i.kind)) {
                    out.calls.insert(bb.id, i);
                    out.any.insert(bb.id, i);
                }
            }
            let later = |m: &mut FxHashMap<BlockId, usize>, b: BlockId, i: usize| {
                let at = m.entry(b).or_insert(i);
                *at = (*at).max(i);
            };
            for (li, lp) in (cx.f.loops.iter().enumerate()).filter(|(_, lp)| lp.depth == 1) {
                out.outermost.extend(lp.body.iter().map(|b| (*b, li)));
            }
            for (b, i, d) in self.function_drops(cx).iter().filter(|(_, _, d)| d.rebinds) {
                let stores = (out.stores.entry(d.slot.clone())).or_insert_with(|| SlotStores {
                    floor: u32::MAX,
                    ..SlotStores::default()
                });
                later(&mut stores.last, *b, *i);
                stores.latest = stores.latest.max(cx.shape.rpo_index(*b));
                stores.loops.extend(out.outermost.get(b));
                later(&mut out.any, *b, *i);
            }
            // A way from a reset reaches a block earlier in reverse postorder only through a back
            // edge, inside the outermost loop around the reset.
            for (b, _, d) in self.function_drops(cx).iter().filter(|(_, _, d)| d.resets) {
                if let Some(stores) = out.stores.get_mut(&d.slot) {
                    let from = (out.outermost.get(b)).map_or(*b, |li| cx.f.loops[*li].header);
                    let at = cx.shape.rpo_index(from).unwrap_or(0);
                    stores.floor = stores.floor.min(at);
                }
            }
            out
        })
    }

    /// The blocks from whose start some normal way reaches a block of `starts` (a way that
    /// raises returns nothing), `None` past the walks' budget. Blocks earlier in reverse
    /// postorder than `floor` are left out: the caller asks only about later ones.
    fn ahead_of(
        &self,
        cx: &GuardInputs<'_, '_>,
        starts: impl IntoIterator<Item = BlockId>,
        floor: u32,
    ) -> Option<FxHashSet<BlockId>> {
        let f = cx.f;
        let budget = (self.lasting).get_or_init(|| Budget::of_function("guards::lasting", f));
        let mut ahead = FxHashSet::default();
        let walked = reach(
            budget,
            starts,
            |b, out| {
                let into = |p: &&BlockId| {
                    normal_succs(f, **p).any(|s| s == b)
                        && cx.shape.rpo_index(**p).is_none_or(|at| at >= floor)
                };
                out.extend(cx.shape.preds(b).iter().filter(into).copied());
            },
            |b| {
                ahead.insert(b);
                Visit::<()>::Expand
            },
        );
        (!walked.is_open()).then_some(ahead)
    }

    /// [`Self::ahead_of`] the blocks of `setters` that reach a return ([`Self::returns_from`]),
    /// down to `floor`: a call or a store on a way that only raises (`raise ValueError(...)`)
    /// sets nothing again before the function returns.
    fn setters_ahead_of(
        &self,
        cx: &GuardInputs<'_, '_>,
        setters: &FxHashMap<BlockId, usize>,
        floor: u32,
    ) -> Option<FxHashSet<BlockId>> {
        let returning: Vec<BlockId> = (setters.keys().copied())
            .filter(|b| self.returns_from(cx, *b))
            .collect();
        self.ahead_of(cx, returning, floor)
    }

    /// Whether some normal way on from the start of block `b` reaches a return. A reset on a way
    /// that only raises leaves the caller's loop (or its next lookup to a handler). An open walk
    /// answers `false`: the reset does not last, and the lookups after it count as before.
    fn returns_from(&self, cx: &GuardInputs<'_, '_>, b: BlockId) -> bool {
        let returns = (self.returns_ahead).get_or_init(|| {
            let ends = (cx.f.blocks.iter())
                .filter(|bb| matches!(bb.terminator, Terminator::Return(_)))
                .map(|bb| bb.id);
            self.ahead_of(cx, ends, 0)
        });
        returns.as_ref().is_some_and(|r| r.contains(&b))
    }

    /// [`CallSite::drops_last`] for a call at instruction `pos`, `false` where a walk is open:
    /// the call's drops do not last.
    pub(crate) fn drops_last(&self, cx: &GuardInputs<'_, '_>, pos: (BlockId, usize)) -> bool {
        let setters = self.setters(cx);
        let ahead = (self.setters_ahead).get_or_init(|| self.setters_ahead_of(cx, &setters.any, 0));
        self.returns_from(cx, pos.0)
            && (ahead.as_ref()).is_some_and(|ahead| nothing_after(cx.f, pos, &setters.any, ahead))
    }

    /// Whether a drop of `slot` at instruction `pos` reaches a return with no call and no store
    /// of the slot after it ([`CallDrop::lasts`]), `false` where a walk is open: the drop does
    /// not last.
    fn lasts(&self, cx: &GuardInputs<'_, '_>, slot: &DroppedSlot, pos: (BlockId, usize)) -> bool {
        let setters = self.setters(cx);
        let calls = (self.calls_ahead).get_or_init(|| self.setters_ahead_of(cx, &setters.calls, 0));
        let stored = (setters.stores.get(slot)).is_some_and(|stores| {
            stores.may_follow(cx, &setters.outermost, pos, || {
                (stores.ahead).get_or_init(|| self.setters_ahead_of(cx, &stores.last, stores.floor))
            })
        });
        !stored
            && self.returns_from(cx, pos.0)
            && (calls.as_ref()).is_some_and(|ahead| nothing_after(cx.f, pos, &setters.calls, ahead))
    }

    /// [`EffectSummary::drops`] of the function's own instructions: the drops its callers see,
    /// an attribute's by the parameters whose objects may hold it. An object the function
    /// constructs is no caller's. A reset inside the function's own lazy initialization of the
    /// same attribute or global, which no flag forces (`_conn = None` in the handler of the
    /// `try` under `if _conn is None:`), runs only while the slot holds nothing: it undoes what
    /// that call set and drops nothing an earlier call kept. A reset lasts ([`CallDrop::lasts`])
    /// where no call and no store of the slot can follow it on a way to a return: heki does not
    /// order those that may set it again after a lookup and before the next.
    pub(crate) fn own_drops(&self, cx: &GuardInputs<'_, '_>) -> Vec<CallDrop> {
        let undoes_own_init = |b: BlockId, d: &SlotDrop| {
            let inside = |r: &&LazyRegion| r.forced.never() && r.blocks[b.0 as usize];
            let keeps_dropped = |r: &LazyRegion| {
                if let Initialized::Attr(obj, a, _) = &r.initialized {
                    let root = cx.shape.copy_root(*obj);
                    let held = d.holder.is_some_and(|h| cx.shape.copy_root(h) == root);
                    return held && d.slot == DroppedSlot::Attr(a.clone());
                }
                let global = |name: &String| DroppedSlot::Global(format!("{}.{name}", cx.module));
                matches!(&r.initialized, Initialized::Global(name) if d.slot == global(name))
            };
            d.resets && (self.regions(cx).iter().filter(inside)).any(keeps_dropped)
        };
        let mut out = Vec::new();
        let callers_see =
            |(b, _, d): &&(BlockId, usize, SlotDrop)| d.to_callers && !undoes_own_init(*b, d);
        for (b, i, d) in self.function_drops(cx).iter().filter(callers_see) {
            let params = match d
                .holder
                .map(|h| self.derived(cx, h).open_means(Derived::ANY))
            {
                Some(o) if o.fresh && o.params == 0 => continue,
                Some(o) => o.params,
                None => 0,
            };
            let same_object = match d.slot {
                DroppedSlot::Global(_) => true,
                DroppedSlot::Attr(_) => {
                    (d.holder).is_some_and(|h| cx.param_index(cx.shape.copy_root(h)).is_some())
                }
                DroppedSlot::Container | DroppedSlot::Cache(_) => false,
            };
            let lasts = d.resets && same_object && self.lasts(cx, &d.slot, (*b, *i));
            let d = CallDrop {
                slot: d.slot.clone(),
                resets: d.resets,
                deletes: d.deletes,
                params,
                only_via: None,
                lasts: if lasts {
                    MayGiven::given(self.facts_at(cx, *b))
                } else {
                    MayGiven::default()
                },
            };
            add_drop(&mut out, d);
        }
        out
    }

    /// Whether `a` and `b` may be one object by what heki knows of where they come from. Only an
    /// object the function constructs is known apart from one a parameter holds, which existed
    /// before the call: two parameters may hold one object (`run(pool, pool)`).
    fn may_be_same(&self, cx: &GuardInputs<'_, '_>, a: VarId, b: VarId) -> bool {
        if cx.shape.copy_root(a) == cx.shape.copy_root(b) {
            return true;
        }
        let da = self.derived(cx, a).open_means(Derived::ANY);
        let db = self.derived(cx, b).open_means(Derived::ANY);
        let made = |d: Derived| d.fresh && d.params == 0;
        let passed = |d: Derived| !d.fresh && d.params != 0;
        !(made(da) && passed(db) || made(db) && passed(da))
    }

    /// The guards of an effect site in block `bb`.
    pub(crate) fn occurrence(&self, cx: &GuardInputs<'_, '_>, bb: BlockId) -> EffectGuards {
        let (once_per, forced) = self.once_per_at(cx, bb).unzip();
        EffectGuards {
            inputs: self.facts_at(cx, bb).into_iter().collect(),
            paths: MayGiven::default(),
            once_per,
            forced: forced.unwrap_or_default(),
            bounded_queue: None,
            kept: self.kept_at(cx, bb),
        }
    }

    /// The binding facts of argument `var` at a call inside `loops`.
    pub(crate) fn binding(
        &self,
        cx: &GuardInputs<'_, '_>,
        var: VarId,
        loops: &[&NaturalLoop],
    ) -> ArgBinding {
        // These facts only relax EFF102 and EFF103, which count a call as running on every
        // iteration unless heki shows that it runs once per object: an argument whose origin
        // the walks did not decide may be an object the caller constructs, in every loop.
        let d = self.derived(cx, var).open_means(Derived::ANY);
        ArgBinding {
            fact: None,
            input: cx.subject(var),
            param_class: None,
            input_changed: cx
                .subject(var)
                .is_some_and(|s| cx.changed_inputs.contains(&(s.param, s.attr))),
            derived_params: d.params,
            derived_fresh: d.fresh,
            stays_in_loops: loops
                .iter()
                .filter(|lp| !d.fresh || !self.fresh_in_loop(cx, var, lp).open_means(true))
                .fold(0, |m, lp| m | loop_bit(lp)),
            holds_dropped: self.holds_dropped(cx, var, loops),
            from_params: false,
        }
    }

    /// What the caller knows of the argument `var` as a constant ([`const_arg`]).
    pub(crate) fn constant(&self, cx: &GuardInputs<'_, '_>, var: VarId) -> Option<ConstArg> {
        const_arg(cx, self.classes(cx), var)
    }

    fn walks(&self, f: &IrFunction) -> &Budget {
        self.walks.get_or_init(|| Budget::of_function("guards", f))
    }

    /// [`Derived`] of `var`: the parameters and constructed instances among the values it may
    /// come from (a union over what reaches it backwards, so no fixpoint is needed).
    fn derived(&self, cx: &GuardInputs<'_, '_>, var: VarId) -> Answer<Derived> {
        let own = |v: VarId| {
            let param = cx.param_index(v).map_or(0, |i| 1u64 << i);
            (Or(param), cx.fresh.contains(&v))
        };
        let next = |v: VarId, out: &mut Vec<VarId>| for_each_origin(cx, v, |w| out.push(w));
        self.origins
            .ask(self.walks(cx.f), var, own, next)
            .map(|fact| {
                let (Or(params), fresh) = *fact;
                Derived { params, fresh }
            })
    }

    /// Whether `var` may come from an object constructed inside `lp` (a constructor call there).
    fn fresh_in_loop(
        &self,
        cx: &GuardInputs<'_, '_>,
        var: VarId,
        lp: &NaturalLoop,
    ) -> Answer<bool> {
        let inside = |v: VarId| match cx.shape.def(v) {
            Def::Inst(b, _) | Def::Phi(b, _) => cx.shape.in_body(lp, b),
            Def::None | Def::Param => false,
        };
        let constructed = |(_, v): (BlockId, VarId)| {
            inside(v) && cx.fresh.contains(&v) && matches!(cx.def(v), Some(InstKind::Call { .. }))
        };
        // A value defined before the loop is the same object in every iteration.
        let next = |(header, v): (BlockId, VarId), out: &mut Vec<(BlockId, VarId)>| {
            if inside(v) {
                for_each_origin(cx, v, |w| {
                    if inside(w) {
                        out.push((header, w));
                    }
                });
            }
        };
        self.fresh_in_loops
            .ask(self.walks(cx.f), (lp.header, var), constructed, next)
            .map(|fresh| *fresh)
    }

    /// The lazy initializations of attributes: [`lazy_init_branches`] that [`initializes`].
    fn attr_regions(&self, cx: &GuardInputs<'_, '_>, cells: &mut Cells) -> Vec<LazyRegion> {
        let def = |v: &VarId| cx.def(*v);
        let mut values: FxHashMap<VarId, FxHashSet<VarId>> = FxHashMap::default();
        let mut out = Vec::new();
        for b in branches(cx.shape, &def) {
            if !initializes(cx.shape, &def, &mut values, &b, cells) {
                continue;
            }
            // An object whose origin the walks did not decide may be one the function
            // constructs, initialized on every call: no `once_per`, as EFF102 and EFF103 count a
            // call as running on every iteration unless heki shows that it runs once. So is one
            // the function unsets right before the test.
            let d = self.derived(cx, b.obj).open_means(Derived::ANY);
            let per_call = d.fresh || unset_before_test(cx, &b);
            out.push(LazyRegion {
                test: b.test,
                forced: forced(cx, &b.also),
                initialized: Initialized::Attr(b.obj, b.attr, b.unset == Unset::Missing),
                root: (!per_call).then_some(d.params),
                blocks: dominated(cx.shape, b.init, cells),
            });
        }
        out
    }

    /// The lazy initializations of items of dicts ([`keyed_tests`]): every path from the miss to
    /// a normal return, or back to the lookup, stores under the key ([`adds_to`]). An item is
    /// kept once per object holding the dict and per key, from the parameters they come from:
    /// none for a module global or a literal key. A holder that may be an object the function
    /// constructs keeps nothing past the call, and a key that may be one and comes from no
    /// parameter misses on every call. Nothing is kept past the call either when the function
    /// drops the dict anywhere ([`Self::drops_own_memo`], `slots` holds the lazy initializations
    /// of attributes and globals), and then only the loops of the function that do not drop it
    /// run the miss once.
    fn keyed_regions(
        &self,
        cx: &GuardInputs<'_, '_>,
        slots: [&[LazyRegion]; 2],
        cells: &mut Cells,
    ) -> Vec<LazyRegion> {
        let mut out = Vec::new();
        for t in keyed_tests(cx) {
            let objects = match (t.container.holder())
                .map(|h| self.derived(cx, h).open_means(Derived::ANY))
            {
                Some(d) if d.fresh => continue,
                Some(d) => d.params,
                None => 0,
            };
            let keys = match self.derived(cx, t.key).open_means(Derived::ANY) {
                _ if literal_key(cx, t.key).is_some() => 0,
                d if d.fresh && d.params == 0 => continue,
                d => d.params,
            };
            let initialized = Initialized::Keyed {
                container: t.container.clone(),
                key: t.key,
            };
            let adds = |i: &Inst| adds_to(cx, &t, &i.kind);
            if sets_on_every_way(cx.f, t.test, t.init, true, adds, cells) {
                let kept = !self.drops_own_memo(cx, &t, &initialized, slots);
                out.push(LazyRegion {
                    test: t.test,
                    initialized,
                    root: kept.then_some(objects | keys),
                    blocks: dominated(cx.shape, t.init, cells),
                    forced: forced(cx, &t.also),
                });
            }
        }
        out
    }

    /// Whether the function drops the dict the lookup `t` looks up, by the test of a drop in a
    /// caller's loop ([`Self::drops_kept`]): before the lookup it misses again, and between the
    /// store and the return (`MEMO.pop(key)`) or on another way the next call misses. A lazy
    /// initialization of the attribute or the global holding the dict (one of `slots`) runs only
    /// while it holds nothing, and drops nothing.
    fn drops_own_memo(
        &self,
        cx: &GuardInputs<'_, '_>,
        t: &KeyedTest,
        kept: &Initialized,
        slots: [&[LazyRegion]; 2],
    ) -> bool {
        let root = |v: VarId| cx.shape.copy_root(v);
        let holds_container = |r: &LazyRegion| match &t.container {
            Container::Attr(holder, b) => matches!(&r.initialized,
                Initialized::Attr(obj, a, _) if a == b && root(*obj) == root(*holder)),
            Container::Global(b) => matches!(&r.initialized, Initialized::Global(a) if a == b),
        };
        // One a parameter forces may run again with the dict there.
        let in_own_init = |b: BlockId| {
            (slots.iter().copied().flatten())
                .any(|r| r.blocks[b.0 as usize] && r.forced.never() && holds_container(r))
        };
        (self.function_drops(cx).iter())
            .any(|(b, _, drop)| self.drops_kept(cx, kept, drop) && !in_own_init(*b))
    }
}

/// What a lazy initialization keeps, with the object holding an attribute (its `param` is left
/// to the caller). A local variable is no slot. A global set is one of the function's module.
fn region_slot(kept: &Initialized, cx: &GuardInputs<'_, '_>) -> Option<(KeptSlot, Option<VarId>)> {
    let attr = |obj: VarId, attr: &String, container, presence| {
        let slot = KeptSlot::Attr {
            param: None,
            attr: attr.clone(),
            container,
            direct: false,
            presence,
        };
        (slot, Some(obj))
    };
    let global = |name: String, container| (KeptSlot::Global { name, container }, None);
    Some(match kept {
        Initialized::Attr(obj, a, presence) => attr(*obj, a, false, *presence),
        Initialized::Global(name) => global(format!("{}.{name}", cx.module), false),
        Initialized::Keyed { container, .. } => match container {
            Container::Attr(obj, a) => attr(*obj, a, true, false),
            Container::Global(name) => global(global_read(cx, name), true),
        },
        Initialized::Local(_) => return None,
    })
}

/// A drop of what a cache or a lazy initialization may keep ([`LocalGuards::kept_drops_of`]).
struct SlotDrop {
    slot: DroppedSlot,
    resets: bool,
    /// An attribute deleted ([`KeptDrop::deletes`]).
    deletes: bool,
    /// A store of a value other than `None` in an attribute or a global: it rebinds a container
    /// held there. A call site lists it only from the loops around it, since a function stores
    /// many attributes and a list of each for every call would grow with their product.
    rebinds: bool,
    /// The object whose attribute an [`DroppedSlot::Attr`] drop drops.
    holder: Option<VarId>,
    /// A drop the function's callers see ([`CallDrop`]): a reset, a cache cleared, or the
    /// container of an attribute or a global emptied by `clear()`.
    to_callers: bool,
}

/// The drops `kind` makes of what a cache or a lazy initialization may keep, each with whether
/// it resets an attribute or a global (sets it to `None` or deletes it) and the object whose
/// attribute it drops, or the container it empties: `f.cache_clear()`, by the function `f` is
/// (any one when heki cannot tell); a container emptied or deleted from (`clear`, `pop`,
/// `popitem`, `remove`, `discard`, `del c[k]`), or given `None` under a key (`c[k] = None`),
/// which a lookup by `c.get(k) is None` misses; an attribute or a global stored or deleted,
/// which rebinds a container held there. A global is named by its fully qualified name: the
/// attribute of an object a module global holds is a global when that object is a module, the
/// module's own binding when stored or deleted, the object it holds when emptied.
fn drops_of(cx: &GuardInputs<'_, '_>, kind: &InstKind) -> Vec<(DroppedSlot, bool, Option<VarId>)> {
    // What an import binds to a name of the function's module, by its fully qualified name. A
    // store or a delete rebinds the module's own name (`bridge._session = None` leaves the global
    // `bridge` imported by value as it was), emptying reaches the object it holds, re-exports
    // chased.
    let attr = |obj: VarId, a: &str, resets: bool, rebinds: bool| {
        let mut out = vec![(DroppedSlot::Attr(a.to_owned()), resets, Some(obj))];
        if let Some(InstKind::LoadGlobal { name, .. }) = cx.def(cx.shape.copy_root(obj)) {
            let binding = format!("{}.{a}", global_read(cx, name));
            let held = if rebinds {
                binding
            } else {
                cx.project.canonical(&binding)
            };
            out.push((DroppedSlot::Global(held), resets, None));
        }
        out
    };
    let emptied = |c: VarId| match container_of(cx, c) {
        Some(Container::Attr(obj, a)) => attr(obj, &a, false, false),
        Some(Container::Global(name)) => {
            vec![(DroppedSlot::Global(global_read(cx, &name)), false, None)]
        }
        None => vec![(DroppedSlot::Container, false, Some(c))],
    };
    match kind {
        InstKind::MethodCall { recv, method, .. } if method == "cache_clear" => {
            let function = match cx.types.get(&cx.shape.copy_root(*recv)) {
                Some(Val::Ref(fqn)) => Some(fqn.clone()),
                _ => None,
            };
            vec![(DroppedSlot::Cache(function), true, None)]
        }
        InstKind::MethodCall { recv, method, .. }
            if matches!(
                method.as_str(),
                "clear" | "pop" | "popitem" | "remove" | "discard"
            ) =>
        {
            emptied(*recv)
        }
        InstKind::SubscriptDelete { obj, .. } => emptied(*obj),
        InstKind::SubscriptStore { obj, value, .. } if is_none(cx, value) => emptied(*obj),
        InstKind::AttrDelete { obj, attr: a } => attr(*obj, a, true, true),
        InstKind::AttrStore {
            obj,
            attr: a,
            value,
        } => attr(*obj, a, is_none(cx, value), true),
        InstKind::StoreGlobal { name, value } => {
            let slot = DroppedSlot::Global(format!("{}.{name}", cx.module));
            vec![(slot, is_none(cx, value), None)]
        }
        _ => Vec::new(),
    }
}

/// Whether the block testing `branch` sets the attribute to `None` before it reads it there,
/// with no call and no other store of an attribute of that name in between (one may be the
/// same object's): each call then takes the branch (`self._conn = None` before
/// `if self._conn is None:`). A test of a value read earlier sees what was there before.
fn unset_before_test(cx: &GuardInputs<'_, '_>, branch: &LazyInitBranch) -> bool {
    if branch.unset == Unset::Missing {
        return false;
    }
    let obj = cx.shape.copy_root(branch.obj);
    let insts = &cx.f.block(branch.test).insts;
    let read = insts.iter().rposition(|i| {
        matches!(&i.kind, InstKind::AttrLoad { obj: o, attr, .. }
            if *attr == branch.attr && cx.shape.copy_root(*o) == obj)
    });
    for inst in insts[..read.unwrap_or(0)].iter().rev() {
        match stored_attr(cx.shape, &inst.kind) {
            Some((o, attr, value)) if attr == branch.attr => {
                return cx.shape.copy_root(o) == obj
                    && matches!(inst.kind, InstKind::AttrStore { .. })
                    && is_none(cx, &value);
            }
            Some(_) => {}
            None if cx.may_call(&inst.kind) => return false,
            None => {}
        }
    }
    false
}

/// The blocks the terminator of block `b` goes on to, without its exception target.
fn normal_succs(f: &IrFunction, b: BlockId) -> impl Iterator<Item = BlockId> {
    let (then, other) = match f.block(b).terminator {
        Terminator::Jump(to) => (Some(to), None),
        Terminator::Branch {
            then_bb, else_bb, ..
        } => (Some(then_bb), Some(else_bb)),
        Terminator::Return(_) | Terminator::Raise(_) | Terminator::Unreachable => (None, None),
    };
    then.into_iter().chain(other)
}

/// Whether no normal way on from instruction `i` of block `b` passes a setter: none of `last`
/// (the last setter of each block holding one) comes after `i` in `b`, and no block `b` goes on
/// to is among `ahead` ([`LocalGuards::ahead_of`] of the setters' blocks).
fn nothing_after(
    f: &IrFunction,
    (b, i): (BlockId, usize),
    last: &FxHashMap<BlockId, usize>,
    ahead: &FxHashSet<BlockId>,
) -> bool {
    last.get(&b).is_none_or(|l| *l <= i) && normal_succs(f, b).all(|s| !ahead.contains(&s))
}

/// Where a function may set again what a drop of it dropped ([`CallDrop::lasts`]): its calls
/// (with reads of attributes a project property is named after) and its stores of a value other
/// than `None` in an attribute or a global. Each block records the last call, the last store per
/// slot and the last of either kind (`any`).
#[derive(Default)]
struct Setters {
    calls: FxHashMap<BlockId, usize>,
    stores: FxHashMap<DroppedSlot, SlotStores>,
    any: FxHashMap<BlockId, usize>,
    /// The outermost loop (an index into `f.loops`) around each block in one.
    outermost: FxHashMap<BlockId, usize>,
}

/// The stores of a value other than `None` in one slot ([`Setters`]).
#[derive(Default)]
struct SlotStores {
    /// The last of each block holding one.
    last: FxHashMap<BlockId, usize>,
    /// The latest of their blocks in reverse postorder.
    latest: Option<u32>,
    /// The outermost loops around them.
    loops: FxHashSet<usize>,
    /// The earliest block in reverse postorder that a way from a reset of the slot can pass:
    /// the reset's, or the header of the outermost loop around it.
    floor: u32,
    /// [`LocalGuards::setters_ahead_of`] their blocks down to `floor`, computed on first use.
    ahead: OnceCell<Option<FxHashSet<BlockId>>>,
}

impl SlotStores {
    /// Whether one of them may follow instruction `i` of block `b` on a way to a return: later
    /// in `b`, or in a block some normal way from `b` reaches (`ahead`, `None` where the walk is
    /// open: one may). Only a block later in reverse postorder or in the loop around `b` can be
    /// one (a way from `b` reaches no earlier block but through a loop), so the walk runs only
    /// where there is such a store: a store on the other arm of an `if` is earlier or later in
    /// that order, and only the walk tells.
    fn may_follow<'s>(
        &self,
        cx: &GuardInputs<'_, '_>,
        outermost: &FxHashMap<BlockId, usize>,
        (b, i): (BlockId, usize),
        ahead: impl FnOnce() -> &'s Option<FxHashSet<BlockId>>,
    ) -> bool {
        if self.last.get(&b).is_some_and(|l| *l > i) {
            return true;
        }
        let later = (cx.shape.rpo_index(b)).is_none_or(|at| self.latest > Some(at))
            || outermost.get(&b).is_some_and(|li| self.loops.contains(li));
        later
            && ahead()
                .as_ref()
                .is_none_or(|ahead| normal_succs(cx.f, b).any(|s| ahead.contains(&s)))
    }
}

/// The fully qualified name of the object the function reads as the module global `name`: what
/// an import binds there, re-exports chased, or its module's own global.
fn global_read(cx: &GuardInputs<'_, '_>, name: &str) -> String {
    let own = || format!("{}.{name}", cx.module);
    let read = (cx.project.module(cx.module)).and_then(|m| m.fixed_import(name).cloned());
    cx.project.canonical(&read.unwrap_or_else(own))
}

/// A container that outlives the call: an attribute of an object, or a module global.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Container {
    Attr(VarId, String),
    Global(String),
}

impl Container {
    /// The object holding the container, none for a module global.
    fn holder(&self) -> Option<VarId> {
        match self {
            Self::Attr(obj, _) => Some(*obj),
            Self::Global(_) => None,
        }
    }
}

/// The container `v` reads, through copies.
fn container_of(cx: &GuardInputs<'_, '_>, v: VarId) -> Option<Container> {
    match cx.def(cx.shape.copy_root(v))? {
        InstKind::AttrLoad { obj, attr, .. } => Some(Container::Attr(*obj, attr.clone())),
        InstKind::LoadGlobal { name, .. } => Some(Container::Global(name.clone())),
        _ => None,
    }
}

/// A lookup of `key` in the dict `container` that missed: `test` ends in it, and only the miss
/// leads to `init`.
struct KeyedTest {
    test: BlockId,
    init: BlockId,
    container: Container,
    key: VarId,
    /// The lookup is a `None` test of `c.get(key)`, which an item `None` also misses.
    by_get: bool,
    /// The other tests that lead to `init` whatever the item is ([`StateTest::also`]).
    also: Vec<(VarId, Found)>,
}

/// The dict classes whose `in` tests the keys and whose items stay until code removes them. A
/// list's `in` tests its elements, and a cache class may evict an item itself.
const MEMO_DICTS: &[&str] = &[
    "builtins.dict",
    "collections.OrderedDict",
    "collections.defaultdict",
];

/// Whether heki infers `v` to be a dict of [`MEMO_DICTS`].
fn is_memo_dict(cx: &GuardInputs<'_, '_>, v: VarId) -> bool {
    matches!(cx.types.get(&cx.shape.copy_root(v)),
        Some(Val::Inst(class, _)) if MEMO_DICTS.contains(&class.as_str()))
}

/// The lookups of a key in a dict that outlives the call ([`is_memo_dict`]), each with the block
/// only its miss leads to: `key in c` (its `else` branch), `key not in c` (its `then` branch),
/// a `None` test of `c.get(key)`, and the handler of `except KeyError:` around `c[key]`
/// ([`key_error_clauses`]).
fn keyed_tests(cx: &GuardInputs<'_, '_>) -> Vec<KeyedTest> {
    let (shape, f) = (cx.shape, cx.f);
    let def = |v: &VarId| cx.def(*v);
    let memo = |v: VarId| container_of(cx, v).filter(|_| is_memo_dict(cx, v));
    let mut out = Vec::new();
    for bb in &f.blocks {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &bb.terminator
        else {
            continue;
        };
        let Some(InstKind::Compare { op, lhs, rhs, .. }) = def(cond) else {
            continue;
        };
        let init = match op {
            CompareOpKind::In => *else_bb,
            CompareOpKind::NotIn => *then_bb,
            _ => continue,
        };
        if let Some(container) = memo(*rhs) {
            out.push(KeyedTest {
                test: bb.id,
                init,
                container,
                key: *lhs,
                by_get: false,
                also: Vec::new(),
            });
        }
    }
    out.retain(|t| shape.preds(t.init) == [t.test]);
    let got = |v: &VarId| match def(&shape.copy_root(*v))? {
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if method == "get"
            && kwargs.is_empty()
            && (args.len() == 1 || args.len() == 2 && is_none(cx, &args[1])) =>
        {
            Some((memo(*recv)?, args[0]))
        }
        _ => None,
    };
    let missed = unset_branches(shape, &def, got).into_iter();
    out.extend(
        missed
            .filter(|t| t.found == Found::None)
            .map(|t| KeyedTest {
                test: t.test,
                init: t.init,
                container: t.subject.0,
                key: t.subject.1,
                by_get: true,
                also: t.also,
            }),
    );
    out.extend(key_error_clauses(cx, memo));
    out
}

/// The `except KeyError:` (or `LookupError`) clauses of a `try` whose body can raise into them
/// only by missing its one lookup `c[key]` of a dict ([`sole_raiser_clauses`]). Besides it the
/// body may load the attribute holding the dict, which raises no `KeyError`. A call, another
/// subscript or an operator there may raise one on every call, also after the item is stored
/// (`try: OTHER["k"]; return MEMO["k"]`), and so may a lazy import that fails.
fn key_error_clauses(
    cx: &GuardInputs<'_, '_>,
    memo: impl Fn(VarId) -> Option<Container>,
) -> Vec<KeyedTest> {
    let lookup = |kind: &InstKind| match kind {
        InstKind::SubscriptLoad {
            obj,
            index,
            is_slice,
            ..
        } => Some((*obj, *index, *is_slice)),
        _ => None,
    };
    let holder = |&(obj, ..): &(VarId, VarId, bool), kind: &InstKind| matches!(kind, InstKind::AttrLoad { dst, .. } if *dst == cx.shape.copy_root(obj));
    let names = ["KeyError", "LookupError"];
    let clauses = sole_raiser_clauses(cx.f, "guards::key_error_clauses", &names, lookup, holder);
    (clauses.into_iter())
        .filter(|(_, _, (_, _, is_slice))| !is_slice)
        .filter_map(|(test, init, (obj, key, _))| {
            Some(KeyedTest {
                test,
                init,
                container: memo(obj)?,
                key,
                by_get: false,
                also: Vec::new(),
            })
        })
        .collect()
}

/// The literal `v` is when it is a key equal on every call, although each run evaluates it anew:
/// a string, a number, a bool or `None`. A bytes literal holds no value to compare.
fn literal_key<'i>(cx: &GuardInputs<'_, 'i>, v: VarId) -> Option<&'i ConstLiteral> {
    let InstKind::Const { literal, .. } = cx.def(cx.shape.copy_root(v))? else {
        return None;
    };
    match literal {
        ConstLiteral::Str(_)
        | ConstLiteral::Int(_)
        | ConstLiteral::Float(_)
        | ConstLiteral::Bool(_)
        | ConstLiteral::None => Some(literal),
        ConstLiteral::Bytes | ConstLiteral::Ellipsis | ConstLiteral::Other => None,
    }
}

/// Whether `kind` stores in the dict `t` looks up an item the lookup of a later call finds: an
/// item under the lookup's key, which for a lookup by `c.get(key)` heki infers to be an instance
/// of a class other than `NoneType`. `c.setdefault(key, v)` counts for the other lookups only:
/// any item under the key makes them find it, and `setdefault` keeps an item `None` that
/// `c.get(key)` misses.
fn adds_to(cx: &GuardInputs<'_, '_>, t: &KeyedTest, kind: &InstKind) -> bool {
    let root = |v: VarId| cx.shape.copy_root(v);
    let (obj, index, value) = match kind {
        InstKind::SubscriptStore {
            obj,
            index,
            value,
            is_slice: false,
            ..
        } => (obj, index, Some(value)),
        InstKind::MethodCall {
            recv,
            method,
            args,
            kwargs,
            star_from: None,
            ..
        } if method == "setdefault" && kwargs.is_empty() && matches!(args.len(), 1 | 2) => {
            (recv, &args[0], None)
        }
        _ => return false,
    };
    let same_key = root(*index) == root(t.key)
        || literal_key(cx, *index).is_some_and(|l| literal_key(cx, t.key) == Some(l));
    let instance = |value: &VarId| {
        matches!(cx.types.get(&root(*value)),
        Some(Val::Inst(class, _)) if !matches!(class.as_str(), "builtins.NoneType" | "types.NoneType"))
    };
    let found = !t.by_get || value.is_some_and(instance);
    let same_container = match (container_of(cx, *obj), &t.container) {
        (Some(Container::Attr(obj, attr)), Container::Attr(holder, a)) => {
            attr == *a && root(obj) == root(*holder)
        }
        (found, wanted) => found.as_ref() == Some(wanted),
    };
    same_container && same_key && found
}

impl<'a> GuardInputs<'_, 'a> {
    /// Whether `kind` may run project code that sets an attribute or a global: a call, or a read
    /// of an attribute named after a project property.
    fn may_call(&self, kind: &InstKind) -> bool {
        match kind {
            InstKind::Call { .. } | InstKind::MethodCall { .. } => true,
            InstKind::AttrLoad { attr, .. } => self.project.names_property(attr),
            _ => false,
        }
    }

    fn def(&self, v: VarId) -> Option<&'a InstKind> {
        self.defs.get(&v).map(|i| &i.kind)
    }

    pub(crate) fn phi(&self, v: VarId) -> Option<(BlockId, &'a PhiNode)> {
        phi_table(self.f, self.phis).get(&v).copied()
    }

    /// The guard subject `v` is: a parameter other than `*args` / `**kwargs`, or an attribute
    /// of one that the function never assigns.
    fn subject(&self, v: VarId) -> Option<GuardSubject> {
        let plain = |i: u8| {
            self.f
                .params
                .get(usize::from(i))
                .is_some_and(|p| !p.is_vararg && !p.is_kwarg)
        };
        if let Some((i, None)) = self.param_alias.get(&v) {
            return plain(*i).then_some(GuardSubject {
                param: *i,
                attr: None,
            });
        }
        match self.param_slot_alias.get(&v)? {
            (i, Slot::Attr(a)) if plain(*i) && !self.stored_attrs.contains(&a.as_str()) => {
                Some(GuardSubject {
                    param: *i,
                    attr: Some(a.clone()),
                })
            }
            _ => None,
        }
    }

    /// [`Self::subject`] whose state the function leaves as its caller's until the test: the
    /// one a truthiness or catalog test of the entry value is a test of.
    fn entry_subject(&self, v: VarId) -> Option<GuardSubject> {
        self.subject(v)
            .filter(|s| !self.changed_inputs.contains(&(s.param, s.attr.clone())))
    }

    /// The subject `value` is for the `None`, `isinstance`, or `hasattr` test `test`
    /// ([`GuardInputs::entry_subject`] is the one of a truthiness test): no change in place
    /// alters a test of identity or class, nor of an attribute the function stores nowhere.
    fn subject_of(&self, value: VarId, test: &GuardTest) -> Option<GuardSubject> {
        match test {
            GuardTest::HasAttr(name) => self
                .subject(value)
                .filter(|_| !self.stored_attrs.contains(&name.as_str())),
            _ => self.subject(value),
        }
    }

    /// The position of parameter variable `v` (below 64).
    fn param_index(&self, v: VarId) -> Option<usize> {
        self.f.params.iter().take(64).position(|p| p.var == v)
    }
}

/// The block and phi defining each phi variable of `f`, built in `cell` on first use.
pub(crate) fn phi_table<'c, 'a>(
    f: &'a IrFunction,
    cell: &'c OnceCell<FxHashMap<VarId, (BlockId, &'a PhiNode)>>,
) -> &'c FxHashMap<VarId, (BlockId, &'a PhiNode)> {
    cell.get_or_init(|| {
        let mut phis = FxHashMap::default();
        for bb in &f.blocks {
            for phi in &bb.phis {
                phis.insert(phi.dst, (bb.id, phi));
            }
        }
        phis
    })
}

/// The bit of loop `lp` in a mask of the loops around a site (`CallSite::once_loops`).
pub fn loop_bit(lp: &NaturalLoop) -> u64 {
    1u64 << lp.depth.saturating_sub(1).min(63)
}

/// The bit of the loop a builtin or a pool runs a callable in once per item
/// (`CallSite::per_item`), at a call inside `depth` loops: it is one level deeper than every
/// loop around the call.
pub fn per_item_bit(depth: u16) -> u64 {
    1u64 << depth.min(63)
}

/// Every path from the block `branch` leads to (`init`) to a normal return, or back to its test,
/// assigns `obj.attr`: a store in a block ends the path, and an exception leaves without a
/// return.
pub(crate) fn initializes(
    shape: &FnShape<'_>,
    def: DefOf<'_, '_>,
    values: &mut FxHashMap<VarId, FxHashSet<VarId>>,
    branch: &LazyInitBranch,
    cells: &mut Cells,
) -> bool {
    let f = shape.f;
    let (tested, attr) = (branch.obj, branch.attr.as_str());
    // The same object: an alias, or the same attribute of an alias of the same base
    // (`self.conn._sock` tested and assigned through two loads of `self.conn`).
    let base_of = |v: &VarId| match def(v) {
        Some(InstKind::AttrLoad { obj, attr, .. }) => Some((*obj, attr.as_str())),
        _ => None,
    };
    let tested_base = base_of(&tested);
    for v in [Some(tested), tested_base.map(|(o, _)| o)]
        .into_iter()
        .flatten()
    {
        values.entry(v).or_insert_with(|| same_values(f, v));
    }
    let aliases = &values[&tested];
    let same = |v: &VarId| {
        aliases.contains(v)
            || matches!(
                (tested_base, base_of(v)),
                (Some((base, a)), Some((o, b))) if a == b && values[&base].contains(&o)
            )
    };
    // A store of a constant the test finds unset (`self._ready = False` under
    // `if not self._ready:`) leaves the test to run the branch again.
    let ends = |value: VarId| {
        let (none, truthy) = match def(&shape.copy_root(value)) {
            Some(InstKind::Const { literal, .. }) => {
                let c = ConstArg::of_literal(literal);
                let none = c.is_some_and(|c| c.class == ConstClass::None);
                (none, c.and_then(|c| c.truthy))
            }
            Some(InstKind::AllocBuiltin { elems, .. }) => (false, display_truthiness(f, elems)),
            Some(InstKind::DictLiteral { entries, .. }) => {
                let written = |e: &DictEntry| matches!(e, DictEntry::KeyValue { .. });
                let truthy = (entries.iter().any(written).then_some(true))
                    .or(entries.is_empty().then_some(false));
                (false, truthy)
            }
            _ => return true,
        };
        match branch.unset {
            Unset::Missing => true,
            Unset::None => !none,
            Unset::Falsy => truthy != Some(false),
        }
    };
    sets_on_every_way(
        f,
        branch.test,
        branch.init,
        true,
        |i| {
            matches!(stored_attr(shape, &i.kind), Some((obj, a, value))
                if a == attr && same(&obj) && ends(value))
        },
        cells,
    )
}

/// Every path from `init` back to `test`, and also every path to a normal return when
/// `by_return` (for what outlives the call), runs an instruction where `sets` holds: such a
/// block ends the path, and exceptions leave without a return.
fn sets_on_every_way<'f>(
    f: &'f IrFunction,
    test: BlockId,
    init: BlockId,
    by_return: bool,
    sets: impl Fn(&'f Inst) -> bool,
    cells: &mut Cells,
) -> bool {
    let mut seen = FxHashSet::default();
    let mut stack = vec![init];
    while let Some(cur) = stack.pop() {
        if !seen.insert(cur) {
            continue;
        }
        if cur == test || !cells.take(1) {
            return false;
        }
        let block = f.block(cur);
        if block.insts.iter().any(&sets) {
            continue;
        }
        if by_return && matches!(block.terminator, Terminator::Return(_)) {
            return false;
        }
        stack.extend(block.terminator.successors());
        stack.extend(block.exc_target);
    }
    true
}

/// Where a lazy initialization's branch runs although what it sets is set, from the other tests
/// that lead to it ([`StateTest::also`]): a truthiness or `None` test of a parameter itself
/// (`if _client is None or force:`, `if self._client and not refresh: return self._client`)
/// runs it again on each call where it holds, which each call decides by what it passes
/// ([`given_at_call`]). Any other test (`or self._reload`, `or self._client.closed`) is assumed
/// not to hold: the branch then runs while what it sets is unset.
fn forced(cx: &GuardInputs<'_, '_>, also: &[(VarId, Found)]) -> MayGiven {
    let mut out = MayGiven::default();
    for &(v, found) in also {
        let none_test = matches!(found, Found::None | Found::NotNone);
        let holds = matches!(found, Found::None | Found::Truthy);
        let (test, subject) = if none_test {
            (GuardTest::IsNone, cx.subject_of(v, &GuardTest::IsNone))
        } else {
            (GuardTest::Truthy, cx.entry_subject(v))
        };
        if let Some(subject) = subject.filter(|s| s.attr.is_none()) {
            out.add(vec![InputGuard {
                subject,
                test,
                holds,
            }]);
        }
    }
    out
}

/// The lazy initializations of module globals (`global _client` and `if _client is None:
/// _client = connect()`), when every path from the branch to a normal return, or back to the
/// test, assigns the global, and no assignment of a constant the test finds unset is followed
/// by a normal return or the test (`_client = None` before the test, or after the
/// initialization; one before a `raise` only undoes a failed one): once per process.
fn global_regions(
    cx: &GuardInputs<'_, '_>,
    classes: &Classes,
    cells: &mut Cells,
) -> Vec<LazyRegion> {
    let f = cx.f;
    let def = |v: &VarId| cx.def(*v);
    let loads_global = |v: &VarId| match def(&cx.shape.copy_root(*v)) {
        Some(InstKind::LoadGlobal { name, .. }) => Some(name.clone()),
        _ => None,
    };
    let tests = unset_branches(cx.shape, &def, loads_global);
    if tests.is_empty() {
        return Vec::new();
    }
    let stores = global_stores(f);
    let mut out = Vec::new();
    for t in tests {
        let assigned = stores
            .get(t.subject.as_str())
            .map_or(&[][..], Vec::as_slice);
        let resets = assigned.iter().any(|&(bb, v)| {
            const_arg(cx, classes, v).is_some_and(|c| t.found.takes(c))
                && returns_or_retests(f, bb, t.test, cells)
        });
        let sets =
            |i: &Inst| matches!(&i.kind, InstKind::StoreGlobal { name, .. } if *name == t.subject);
        if !resets && sets_on_every_way(f, t.test, t.init, true, sets, cells) {
            out.push(LazyRegion {
                test: t.test,
                initialized: Initialized::Global(t.subject.clone()),
                root: Some(0),
                blocks: dominated(cx.shape, t.init, cells),
                forced: forced(cx, &t.also),
            });
        }
    }
    out
}

/// Whether a path from block `from` (itself included) reaches a normal return or `test`, along
/// normal and exception edges.
fn returns_or_retests(f: &IrFunction, from: BlockId, test: BlockId, cells: &mut Cells) -> bool {
    let mut seen: FxHashSet<BlockId> = std::iter::once(from).collect();
    let mut stack = vec![from];
    while let Some(cur) = stack.pop() {
        let block = f.block(cur);
        if cur == test || matches!(block.terminator, Terminator::Return(_)) || !cells.take(1) {
            return true;
        }
        for next in block
            .terminator
            .successors()
            .into_iter()
            .chain(block.exc_target)
        {
            if seen.insert(next) {
                stack.push(next);
            }
        }
    }
    false
}

/// The lazy initializations of local variables: a branch of a test of a value merging paths,
/// such as the one a loop carries, that every path from it back to the test leaves taking the
/// other branch: `if conn is None: conn = connect()`, or a first-iteration flag (`if first:
/// ...; first = False`). They count for the loops that carry what the branch set ([`stays_set`]);
/// never per call, as each call starts without it.
fn local_regions(
    cx: &GuardInputs<'_, '_>,
    classes: &Classes,
    cells: &mut Cells,
) -> Vec<LazyRegion> {
    let f = cx.f;
    if f.loops.is_empty() {
        return Vec::new();
    }
    let def = |v: &VarId| cx.def(*v);
    let merging = |v: &VarId| {
        let p = cx.shape.copy_root(*v);
        // A variable a nested scope stores in is read from its cell, which holds what the
        // function binds and what those stores put there ([`cell_store_calls`]).
        if let Some(InstKind::LoadCell { name, .. }) = cx.def(p) {
            let name = name.as_str();
            return cx.cell_stores.contains_key(name).then_some((p, name));
        }
        cx.phi(p)?;
        Some((p, f.var_name(p)?))
    };
    let tests: Vec<StateTest<(VarId, &str)>> = state_tests(cx.shape, &def, merging)
        .into_iter()
        .filter(|t| cx.shape.loop_depth(t.test) > 0)
        .collect();
    if tests.is_empty() {
        return Vec::new();
    }
    let def_block: FxHashMap<VarId, BlockId> = f
        .blocks
        .iter()
        .flat_map(|b| b.insts.iter().filter_map(|i| Some((i.kind.dst()?, b.id))))
        .collect();
    let mut out = Vec::new();
    for t in tests {
        let name = t.subject.1;
        // An assignment ends the path; a re-read of the name in an exception block is none.
        let assigns = |i: &Inst| {
            !matches!(
                i.kind,
                InstKind::LoadName { .. } | InstKind::LoadCell { .. }
            ) && i.kind.dst().is_some_and(|d| f.var_name(d) == Some(name))
        };
        if !sets_on_every_way(f, t.test, t.init, false, assigns, cells) {
            continue;
        }
        let blocks = dominated(cx.shape, t.init, cells);
        let set_here = |v: VarId| def_block.get(&v).is_some_and(|b| blocks[b.0 as usize]);
        // A call of a nested function storing in the tested cell inside the loop may unset it.
        let stores = match cx.def(t.subject.0) {
            Some(InstKind::LoadCell { .. }) => Some(cell_store_calls(cx, name)),
            _ => None,
        };
        let stored_in = |lp: &NaturalLoop| {
            stores.as_ref().is_some_and(|calls| {
                (calls.as_ref()).is_none_or(|calls| calls.iter().any(|b| cx.shape.in_body(lp, *b)))
            })
        };
        let mut carried = 0;
        for lp in f.loops.iter().filter(|lp| cx.shape.in_body(lp, t.test)) {
            if !stored_in(lp) && stays_set(cx, classes, &t, lp, &set_here, cells) {
                carried |= loop_bit(lp);
            }
        }
        if carried != 0 {
            out.push(LazyRegion {
                test: t.test,
                initialized: Initialized::Local(carried),
                root: None,
                blocks,
                forced: forced(cx, &t.also),
            });
        }
    }
    out
}

/// The blocks calling the functions that alone store in the variable `name`
/// ([`GuardInputs::cell_stores`]): their calls run the stores. `None` when one of those functions
/// is used otherwise (handed on, stored, merged with another value, or held in a variable a
/// nested scope reads), as it may then be called anywhere.
fn cell_store_calls(cx: &GuardInputs<'_, '_>, name: &str) -> Option<Vec<BlockId>> {
    let f = cx.f;
    let functions = aliases_of(f, cx.cell_stores.get(name)?.iter().copied());
    let captured = |v: &VarId| {
        f.var_name(*v)
            .is_some_and(|n| f.captured_vars.iter().any(|c| c == n))
    };
    if functions.iter().any(captured) {
        return None;
    }
    let mut calls = Vec::new();
    for bb in &f.blocks {
        let merged = (bb.phis.iter()).any(|p| {
            !functions.contains(&p.dst) && p.incoming.iter().any(|(_, v)| functions.contains(v))
        });
        if merged {
            return None;
        }
        for inst in &bb.insts {
            let used = (inst.kind.operands().iter())
                .filter(|v| functions.contains(v))
                .count();
            match &inst.kind {
                _ if used == 0 => {}
                InstKind::Copy { dst, .. } if functions.contains(dst) => {}
                InstKind::Call {
                    callee_var: Some(c),
                    ..
                } if used == 1 && functions.contains(c) => calls.push(bb.id),
                _ => return None,
            }
        }
    }
    Some(calls)
}

/// Whether the tested local takes the other branch of `t` in every iteration of `lp` after the
/// one that ran `t.init`: every value it can have at the test then comes, through copies and
/// the phis inside the loop, from a constant (or display) the test decides against the
/// branch, or, for a branch on an unset value, from another value the branch's region
/// computes (`set_here`; a client is taken as set, as for an attribute). A value computed
/// elsewhere in the loop may be unset again. A phi of the loop's header passes on its values
/// from the back edges only; the one from before the loop is that of the first iteration.
fn stays_set(
    cx: &GuardInputs<'_, '_>,
    classes: &Classes,
    t: &StateTest<(VarId, &str)>,
    lp: &NaturalLoop,
    set_here: &dyn Fn(VarId) -> bool,
    cells: &mut Cells,
) -> bool {
    let inside: FxHashSet<BlockId> = lp.body.iter().copied().collect();
    let mut seen = FxHashSet::default();
    let mut stack = match cx.def(t.subject.0) {
        // A cell holds the last value the function bound to the variable: in an iteration
        // after the first, one of the bindings inside the loop.
        Some(InstKind::LoadCell { name, .. }) => (lp.body.iter())
            .flat_map(|b| &cx.f.block(*b).insts)
            .filter(|i| {
                !matches!(
                    i.kind,
                    InstKind::LoadName { .. } | InstKind::LoadCell { .. }
                )
            })
            .filter_map(|i| i.kind.dst())
            .filter(|d| cx.f.var_name(*d) == Some(name.as_str()))
            .collect(),
        _ => vec![t.subject.0],
    };
    let kept = 'walk: {
        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some((bb, phi)) = cx.phi(v) {
                if !inside.contains(&bb) {
                    break 'walk false;
                }
                let header = bb == lp.header;
                stack.extend(
                    phi.incoming
                        .iter()
                        .filter(|(pred, _)| !header || inside.contains(pred))
                        .map(|(_, w)| *w),
                );
                continue;
            }
            let keeps_off = match cx.def(v) {
                Some(InstKind::Copy { src, .. }) => {
                    stack.push(*src);
                    continue;
                }
                Some(InstKind::LoadName { .. }) | None => false,
                Some(kind) => match const_arg(cx, classes, v) {
                    Some(c) => t.found.excluded_by(c),
                    None => {
                        t.found.unset() && !matches!(kind, InstKind::Const { .. }) && set_here(v)
                    }
                },
            };
            if !keeps_off {
                break 'walk false;
            }
        }
        true
    };
    cells.take(inside.len() + seen.len()) && kept
}

/// `root`, its copies and phis, and the builder's re-reads of its variable in blocks only an
/// exception reaches (`LoadName` of the same name, as after a `finally` in a handler).
fn same_values(f: &IrFunction, root: VarId) -> FxHashSet<VarId> {
    let name = f.var_name(root);
    let reloads = f
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter_map(|i| match &i.kind {
            InstKind::LoadName { dst, name: n } if Some(n.as_str()) == name => Some(*dst),
            _ => None,
        });
    aliases_of(f, std::iter::once(root).chain(reloads))
}

/// Membership (by block id) of the blocks reachable from `d` that no path from the entry
/// reaches without running through `d` (normal and exception edges): the blocks `d` dominates,
/// and, when no path from the entry reaches `d`, the blocks reachable from it that no such path
/// reaches either. It takes two cells per block of the function, for its walks and the
/// membership kept.
pub(crate) fn dominated(shape: &FnShape<'_>, d: BlockId, cells: &mut Cells) -> Vec<bool> {
    let f = shape.f;
    cells.take(2 * f.blocks.len());
    let mut from_d = vec![false; f.blocks.len()];
    let mut stack = vec![d];
    while let Some(cur) = stack.pop() {
        if !std::mem::replace(&mut from_d[cur.0 as usize], true) {
            stack.extend(shape.succs(cur));
        }
    }
    // A block the entry reaches is in the set when `d` dominates it. A block it does not reach
    // is in the set when `d` reaches it, which only a `d` the entry does not reach can do: no
    // path from the entry reaches the block, so none avoids `d`.
    let tree = shape.dominators();
    from_d
        .iter()
        .zip(&f.blocks)
        .map(|(&from_d, bb)| from_d && (!shape.reachable(bb.id) || tree.dominates(d, bb.id)))
        .collect()
}

/// What the caller knows of the argument `var`: the constant it is (through copies), or its
/// exact class among `classes`. A list, set, or dict display has a truthiness only as the
/// argument alone, so nothing can have filled or emptied it.
fn const_arg(cx: &GuardInputs<'_, '_>, classes: &Classes, var: VarId) -> Option<ConstArg> {
    if let Some(InstKind::Const { literal, .. }) = cx.def(cx.shape.copy_root(var)) {
        return ConstArg::of_literal(literal);
    }
    let class = *classes.get(&var)?;
    let alone = || cx.uses.get(&var).is_some_and(|u| u.len() == 1);
    let truthy = match cx.def(var) {
        Some(InstKind::AllocBuiltin {
            kind: BuiltinKind::Tuple,
            elems,
            ..
        }) => display_truthiness(cx.f, elems),
        Some(InstKind::AllocBuiltin { elems, .. }) if alone() => display_truthiness(cx.f, elems),
        Some(InstKind::DictLiteral { entries, .. }) if alone() => entries
            .iter()
            .any(|e| matches!(e, DictEntry::KeyValue { .. }))
            .then_some(true)
            .or(entries.is_empty().then_some(false)),
        _ => None,
    };
    Some(ConstArg {
        class,
        truthy,
        positive: None,
    })
}

/// Whether a list, tuple, or set display of `elems` is truthy: true with an element written
/// as itself, false with none, unknown when every element is unpacked (`[*parts]` is empty when
/// `parts` is).
fn display_truthiness(f: &IrFunction, elems: &[VarId]) -> Option<bool> {
    if elems.iter().any(|v| !f.is_unpacked(*v)) {
        Some(true)
    } else {
        elems.is_empty().then_some(false)
    }
}

/// The exact classes of a function's values ([`known_classes`]).
type Classes = FxHashMap<VarId, ConstClass>;

/// What [`known_classes`] knows of a value so far.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClassState {
    /// No value reaches it yet (a phi or copy not reached by the fixpoint).
    Unset,
    Exact(ConstClass),
    /// Values of different or unknown classes reach it.
    Mixed,
}

impl ClassState {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unset, s) | (s, Self::Unset) => s,
            (Self::Exact(a), Self::Exact(b)) if a == b => self,
            _ => Self::Mixed,
        }
    }
}

/// The passes [`known_classes`] takes at most; past them only the definitions' own classes are
/// known, none of a copy or phi.
const CLASS_PASSES: usize = 8;

/// The exact class of every value of the function that has one ([`exact_classes`]): a
/// constant, a list, tuple, set, or dict display or comprehension, a buffer the function
/// constructs ([`ConstClass::of_buffer`]), or the result of a call of project functions that
/// each return one class ([`GuardInputs::call_classes`]).
fn known_classes(cx: &GuardInputs<'_, '_>) -> Classes {
    exact_classes(cx.shape, |v, kind| leaf_class(cx, v, kind))
}

/// The class every value of `values` has exactly, when they agree, by their constants and
/// displays alone: what calling a function returning them gives
/// ([`crate::resolver::ReturnFact::class`]), which the declarations see without types.
pub(crate) fn agreed_class(shape: &FnShape<'_>, values: &[VarId]) -> Option<ConstClass> {
    // Most functions return a value of neither kind: no fixpoint for them.
    let may_agree = |v: &VarId| {
        let root = shape.copy_root(*v);
        matches!(shape.def(root), Def::Phi(..))
            || shape
                .inst(root)
                .is_some_and(|i| value_class(&i.kind).is_some())
    };
    if !values.iter().all(may_agree) {
        return None;
    }
    let classes = exact_classes(shape, |_, kind| value_class(kind));
    let (first, rest) = values.split_first()?;
    let class = *classes.get(first)?;
    rest.iter()
        .all(|v| classes.get(v) == Some(&class))
        .then_some(class)
}

/// The class every value of the function that has one has exactly: the class every value it
/// may be (through copies and phis) has, each by `leaf` of its definition. A monotone fixpoint
/// over copies and phis in reverse postorder: a value only goes from unset to a class to mixed.
fn exact_classes(
    shape: &FnShape<'_>,
    leaf: impl Fn(VarId, &InstKind) -> Option<ConstClass>,
) -> Classes {
    let f = shape.f;
    let mut state: FxHashMap<VarId, ClassState> = FxHashMap::default();
    let mut merges: Vec<(VarId, Vec<VarId>)> = Vec::new();
    for b in shape.rpo() {
        let block = f.block(*b);
        for phi in &block.phis {
            let inputs = phi.incoming.iter().map(|(_, w)| *w);
            merges.push((phi.dst, inputs.filter(|w| *w != phi.dst).collect()));
        }
        for inst in &block.insts {
            match &inst.kind {
                InstKind::Copy { dst, src } => merges.push((*dst, vec![*src])),
                kind => {
                    if let Some(dst) = kind.dst() {
                        let class = leaf(dst, kind);
                        state.insert(dst, class.map_or(ClassState::Mixed, ClassState::Exact));
                    }
                }
            }
        }
    }
    for (dst, _) in &merges {
        state.insert(*dst, ClassState::Unset);
    }
    // A value neither a merge nor defined in a reached block (a parameter) is of unknown class.
    let of = |state: &FxHashMap<VarId, ClassState>, v: &VarId| {
        state.get(v).copied().unwrap_or(ClassState::Mixed)
    };
    let mut settled = false;
    for _ in 0..CLASS_PASSES {
        let mut changed = false;
        for (dst, inputs) in &merges {
            let joined = inputs
                .iter()
                .fold(ClassState::Unset, |acc, w| acc.join(of(&state, w)));
            let old = of(&state, dst);
            let new = old.join(joined);
            if new != old {
                state.insert(*dst, new);
                changed = true;
            }
        }
        if !changed {
            settled = true;
            break;
        }
    }
    if !settled {
        for (dst, _) in &merges {
            state.insert(*dst, ClassState::Mixed);
        }
    }
    state
        .into_iter()
        .filter_map(|(v, s)| match s {
            ClassState::Exact(c) => Some((v, c)),
            ClassState::Unset | ClassState::Mixed => None,
        })
        .collect()
}

/// The class of the value `kind` defines (`v`), when it is exact.
fn leaf_class(cx: &GuardInputs<'_, '_>, v: VarId, kind: &InstKind) -> Option<ConstClass> {
    value_class(kind)
        .or_else(|| constructed_class(cx, v, kind))
        .or_else(|| cx.call_classes.get(&v).copied())
}

/// The class of the constant or display `kind` defines.
fn value_class(kind: &InstKind) -> Option<ConstClass> {
    match kind {
        InstKind::Const { literal, .. } => Some(ConstArg::of_literal(literal)?.class),
        InstKind::AllocBuiltin { kind, .. } => ConstClass::of_builtin(*kind),
        InstKind::DictLiteral { .. } => Some(ConstClass::Dict),
        _ => None,
    }
}

/// The class of the object the call `kind` (defining `v`) constructs, when it is exact: an
/// `io.StringIO` / `io.BytesIO` buffer, or the container a comprehension frame builds and
/// returns (Python 3.11, `__comp_<id>(...)`, the only call without a callee value).
fn constructed_class(cx: &GuardInputs<'_, '_>, v: VarId, kind: &InstKind) -> Option<ConstClass> {
    if let InstKind::Call {
        callee_var: Some(c),
        ..
    } = kind
        && let Some(Val::Ref(fqn)) = cx.types.get(c)
        && let Some((module, name)) = fqn.rsplit_once('.')
    {
        return ConstClass::of_buffer(module, name);
    }
    if let InstKind::MethodCall { recv, method, .. } = kind
        && let Some(Val::Ref(module)) = cx.types.get(recv)
    {
        return ConstClass::of_buffer(module, method);
    }
    if let InstKind::Call {
        callee_var: None, ..
    } = kind
        && let Some(Val::Inst(class, _)) = cx.types.get(&v)
    {
        let kind = BuiltinKind::from_name(class.strip_prefix("builtins.")?)?;
        return ConstClass::of_builtin(kind);
    }
    None
}

// ------------------------------------------------------------------------ finished futures

/// What a done fact is about: a value (through copies), or an attribute of one that the
/// function never assigns (`self._future`, read again for every use).
type FutureKey = (VarId, Option<String>);

fn future_key(cx: &GuardInputs<'_, '_>, v: VarId) -> FutureKey {
    let v = cx.shape.copy_root(v);
    match cx.def(v) {
        Some(InstKind::AttrLoad { obj, attr, .. }) if !cx.stored_attrs.contains(&attr.as_str()) => {
            (cx.shape.copy_root(*obj), Some(attr.clone()))
        }
        _ => (v, None),
    }
}

/// The future an `await` sees finish: awaiting the result of a catalog call that completes
/// only once the future it is handed is done (`EcosystemEntry::done_when_awaited`,
/// `await asyncio.wrap_future(f)`), through copies.
fn finished_by(cx: &GuardInputs<'_, '_>, kind: &InstKind) -> Option<FutureKey> {
    let InstKind::Await { value, .. } = kind else {
        return None;
    };
    // `wrap_future(f)`, or `asyncio.wrap_future(f)` on the module.
    let (symbol, args, star_from) = match cx.def(cx.shape.copy_root(*value))? {
        InstKind::Call {
            callee_var: Some(callee),
            args,
            star_from,
            ..
        } => match cx.types.get(callee)? {
            Val::Ref(symbol) => (symbol.clone(), args, star_from),
            _ => return None,
        },
        InstKind::MethodCall {
            recv,
            method,
            args,
            star_from,
            ..
        } => match cx.types.get(recv)? {
            Val::Ref(module) => (format!("{module}.{method}"), args, star_from),
            _ => return None,
        },
        _ => return None,
    };
    let k = cx.project.catalog(cx.kb, &symbol)?.done_when_awaited?;
    if star_from.is_some_and(|s| s <= k) {
        return None;
    }
    Some(future_key(cx, *args.get(usize::from(k))?))
}

// ------------------------------------------------------------------ the input facts dataflow

fn is_none(cx: &GuardInputs<'_, '_>, v: &VarId) -> bool {
    matches!(
        cx.def(*v),
        Some(InstKind::Const {
            literal: ConstLiteral::None,
            ..
        })
    )
}

/// Facts as a bit set: bit `2 * a` says atom `a` holds, bit `2 * a + 1` that it fails. Atoms
/// are the input tests (`Facts::tests`, first) and the values that tell which edge into an `and`
/// / `or` merge was taken (`Facts::merged`); atoms past [`ATOMS`] are not tracked (fewer facts,
/// never wrong ones), and the last pair marks an impossible state.
type FactSet = u64;

/// How many atoms are tracked; the next pair of bits is [`IMPOSSIBLE`].
const ATOMS: u32 = 31;
/// An infeasible state: both bits of the reserved last atom.
const IMPOSSIBLE: FactSet = 0b11 << (2 * ATOMS);
const HOLDS: FactSet = 0x5555_5555_5555_5555;

/// The fact that atom `a` has truthiness `holds` (nothing for an untracked atom).
fn fact(a: u32, holds: bool) -> FactSet {
    let bit = 2 * a.min(ATOMS) + u32::from(!holds);
    FactSet::from(a < ATOMS) << bit
}

fn contradictory(facts: FactSet) -> bool {
    facts & HOLDS & (facts >> 1) != 0
}

/// What holds on the edges out of one block, by target (`None`: the edge is infeasible).
type OutEdges = Vec<(BlockId, Option<FactSet>)>;

/// The variables a [`Facts::decompose`] is inside, and what it found for each variable and
/// truthiness whose result does not depend on the path to it (while one branch is decided).
#[derive(Default)]
struct Decomposing {
    stack: Vec<VarId>,
    done: FxHashMap<(VarId, bool), FactSet>,
}

/// A test of a value a phi merges (`isinstance(buf, str)` after `buf = StringIO()` on one
/// branch only): the value along each edge into the phi decides it, or is an input whose test
/// is an atom, or tells nothing.
struct PhiTest {
    /// The block of the phi.
    block: BlockId,
    /// The outcome of the test its truthiness means.
    polarity: bool,
    /// What the test is along the edge from each predecessor of the phi's block.
    edges: Vec<(BlockId, EdgeOutcome)>,
}

/// [`PhiTest::edges`]: what the test of the value one edge brings into the phi is.
#[derive(Clone, Copy)]
enum EdgeOutcome {
    /// The value's class decides it.
    Decided(bool),
    /// The value is an input, and this atom is its test.
    Atom(u32),
    Unknown,
}

/// A forward must-analysis of the conditions that hold at each block: branch edges add what
/// their condition says (through copies, `not`, the phis of `and` / `or` / conditional
/// expressions, and the edges into the phi of a tested value), merges keep what holds on every
/// edge, infeasible edges drop out.
struct Facts<'c, 'f, 'a> {
    cx: &'c GuardInputs<'f, 'a>,
    /// The exact classes of the function's values.
    classes: &'c Classes,
    /// The input tests, interned (their atoms).
    tests: Vec<(GuardSubject, GuardTest)>,
    /// The input test a value is, and the outcome its truthiness means.
    test_of: FxHashMap<VarId, (u32, bool)>,
    /// The tests of values a phi merges, by the value that is the test.
    phi_tests: FxHashMap<VarId, PhiTest>,
    /// The budget of the edges [`Self::phi_tests`] keep, proportional to the function's source:
    /// past it a test of a merged value is no guard (the effect is kept).
    phi_cells: Cells,
    /// The values whose truthiness tells which edge into an `and` / `or` merge was taken, with
    /// their atoms (after the tests).
    merged: FxHashMap<VarId, u32>,
    /// The futures known done ([`finished_by`], `f.done()`), with their atoms: they follow the
    /// merges' and only ever hold, as a future not done yet may finish at any time.
    futures: FxHashMap<FutureKey, u32>,
    /// The atom of the first future.
    first_future: u32,
    /// Where each future is first seen finish in a block: the position of the first `await`.
    awaited: FxHashMap<(FutureKey, BlockId), usize>,
    /// The `f.done()` values, with the atom of `f`.
    done_of: FxHashMap<VarId, u32>,
    /// By block: the futures its `await`s see finish, which hold on its normal edges out.
    finishing: Vec<FactSet>,
    /// What holds on the edges out of each block, by target, once the block is done; `None`:
    /// the edge is infeasible.
    edges: Vec<Option<OutEdges>>,
}

impl<'c, 'f, 'a> Facts<'c, 'f, 'a> {
    /// The input tests and the futures known done of the function, and the ones at the entry
    /// of every block.
    fn run(cx: &'c GuardInputs<'f, 'a>, classes: &'c Classes) -> LocalFacts {
        let mut facts = Self {
            cx,
            classes,
            tests: Vec::new(),
            test_of: FxHashMap::default(),
            phi_tests: FxHashMap::default(),
            phi_cells: Cells::of(cx.f),
            merged: FxHashMap::default(),
            futures: FxHashMap::default(),
            first_future: 0,
            awaited: FxHashMap::default(),
            done_of: FxHashMap::default(),
            finishing: Vec::new(),
            edges: Vec::new(),
        };
        facts.find_tests();
        if facts.tests.is_empty() && facts.futures.is_empty() {
            return LocalFacts::default();
        }
        facts.edges = vec![None; cx.f.blocks.len()];
        let tests = u32::try_from(facts.tests.len())
            .unwrap_or(u32::MAX)
            .min(ATOMS);
        let solved: Vec<FactSet> = facts
            .solve()
            .into_iter()
            .map(|set| set.unwrap_or(0))
            .collect();
        let entry = solved
            .iter()
            .map(|set| {
                (0..tests)
                    .flat_map(|i| [(i, true), (i, false)])
                    .filter(|&(i, holds)| set & fact(i, holds) != 0)
                    .collect()
            })
            .collect();
        let finished = if facts.futures.is_empty() {
            Vec::new()
        } else {
            solved
        };
        LocalFacts {
            tests: facts.tests,
            entry,
            futures: facts.futures,
            awaited: facts.awaited,
            finished,
        }
    }

    /// Intern the input tests among the values branch conditions are made of.
    fn find_tests(&mut self) {
        let cx = self.cx;
        let mut stack: Vec<VarId> =
            cx.f.blocks
                .iter()
                .filter_map(|b| match b.terminator {
                    Terminator::Branch { cond, .. } => Some(cond),
                    _ => None,
                })
                .collect();
        let mut seen = FxHashSet::default();
        let mut merged = Vec::new();
        let mut done_tests = Vec::new();
        let mut equalities = Vec::new();
        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some(future) = self.done_test(v) {
                done_tests.push((v, future));
            }
            if let Some((subject, test, polarity)) = self.test(v) {
                let atom = self.intern(subject, test);
                self.test_of.insert(v, (atom, polarity));
            } else if let Some(test) = self.phi_test(v) {
                self.phi_tests.insert(v, test);
            } else if let Some(test) = self.equality_test(v) {
                equalities.push((v, test));
            }
            match cx.def(v) {
                Some(InstKind::Copy { src, .. })
                | Some(InstKind::UnaryOp {
                    op: UnaryOpKind::Not,
                    operand: src,
                    ..
                }) => stack.push(*src),
                _ => {
                    if let Some((_, phi)) = self.cx.phi(v) {
                        for (_, w) in &phi.incoming {
                            merged.push(*w);
                            stack.push(*w);
                        }
                    }
                }
            }
        }
        self.intern_equalities(equalities, &merged, &done_tests);
        let first = u32::try_from(self.tests.len()).unwrap_or(u32::MAX);
        for w in merged {
            let next = first.saturating_add(u32::try_from(self.merged.len()).unwrap_or(u32::MAX));
            self.merged.entry(w).or_insert(next);
        }
        self.first_future =
            first.saturating_add(u32::try_from(self.merged.len()).unwrap_or(u32::MAX));
        for (v, future) in done_tests {
            let a = self.future_atom(future);
            self.done_of.insert(v, a);
        }
        for (i, bb) in cx.f.blocks.iter().enumerate() {
            for (at, inst) in bb.insts.iter().enumerate() {
                if let Some(future) = finished_by(cx, &inst.kind) {
                    let a = self.future_atom(future.clone());
                    self.awaited.entry((future, bb.id)).or_insert(at);
                    if self.finishing.is_empty() {
                        self.finishing = vec![0; cx.f.blocks.len()];
                    }
                    self.finishing[i] |= fact(a, true);
                }
            }
        }
    }

    /// Intern the equality tests `equalities` ([`Self::equality_test`]) while an atom is left
    /// for every other test, every merge and every future: atoms past [`ATOMS`] are not tracked,
    /// and a function comparing an input with many literals keeps the facts it has without them.
    fn intern_equalities(
        &mut self,
        equalities: Vec<(VarId, (GuardSubject, GuardTest, bool))>,
        merged: &[VarId],
        done_tests: &[(VarId, FutureKey)],
    ) {
        if equalities.is_empty() {
            return;
        }
        let cx = self.cx;
        let merges: FxHashSet<VarId> = merged.iter().copied().collect();
        let futures: FxHashSet<FutureKey> = (done_tests.iter().map(|(_, f)| f.clone()))
            .chain(
                cx.f.blocks
                    .iter()
                    .flat_map(|b| &b.insts)
                    .filter_map(|i| finished_by(cx, &i.kind)),
            )
            .collect();
        let limit = (ATOMS as usize).saturating_sub(merges.len() + futures.len());
        for (v, (subject, test, polarity)) in equalities {
            let key = (subject, test);
            if self.tests.len() < limit || self.tests.contains(&key) {
                let atom = self.intern(key.0, key.1);
                self.test_of.insert(v, (atom, polarity));
            }
        }
    }

    /// The test `v` makes of an input with literals, as [`GuardTest::Equals`]: `x == "a"` or
    /// `x != "a"` (either operand the literal), `x in ("a", "b")` or `not in` with a tuple, list
    /// or set display of literals, and the outcome its truthiness means. `in` compares the
    /// items with `==`.
    fn equality_test(&self, v: VarId) -> Option<(GuardSubject, GuardTest, bool)> {
        let cx = self.cx;
        let InstKind::Compare { op, lhs, rhs, .. } = cx.def(v)? else {
            return None;
        };
        let literal = |w: &VarId| match cx.def(*w)? {
            InstKind::Const { literal, .. } => crate::resolver::literal_value(literal),
            _ => None,
        };
        let (value, mut literals, holds) = match op {
            CompareOpKind::Eq | CompareOpKind::NotEq => {
                let (value, l) = match (literal(lhs), literal(rhs)) {
                    (None, Some(l)) => (*lhs, l),
                    (Some(l), None) => (*rhs, l),
                    _ => return None,
                };
                (value, vec![l], *op == CompareOpKind::Eq)
            }
            CompareOpKind::In | CompareOpKind::NotIn => {
                let InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                    elems,
                    ..
                } = cx.def(*rhs)?
                else {
                    return None;
                };
                let literals = elems.iter().map(literal).collect::<Option<Vec<_>>>()?;
                (*lhs, literals, *op == CompareOpKind::In)
            }
            _ => return None,
        };
        literals.sort();
        literals.dedup();
        Some((cx.entry_subject(value)?, GuardTest::Equals(literals), holds))
    }

    /// The atom of `future`, interned.
    fn future_atom(&mut self, future: FutureKey) -> u32 {
        let next = self
            .first_future
            .saturating_add(u32::try_from(self.futures.len()).unwrap_or(u32::MAX));
        *self.futures.entry(future).or_insert(next)
    }

    /// The future `v` asks about: `f.done()`.
    fn done_test(&self, v: VarId) -> Option<FutureKey> {
        match self.cx.def(v)? {
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if method == "done" && args.is_empty() && kwargs.is_empty() => {
                Some(future_key(self.cx, *recv))
            }
            _ => None,
        }
    }

    /// The atom of the input test `(subject, test)`.
    fn intern(&mut self, subject: GuardSubject, test: GuardTest) -> u32 {
        let key = (subject, test);
        let i = match self.tests.iter().position(|t| *t == key) {
            Some(i) => i,
            None => {
                self.tests.push(key);
                self.tests.len() - 1
            }
        };
        u32::try_from(i).unwrap_or(u32::MAX)
    }

    /// The input test `v` is: a subject itself (truthiness), or a [`Self::tested`] test of one;
    /// with the outcome its truthiness means.
    fn test(&self, v: VarId) -> Option<(GuardSubject, GuardTest, bool)> {
        let cx = self.cx;
        if let Some(s) = cx.entry_subject(v) {
            return Some((s, GuardTest::Truthy, true));
        }
        let (value, test, polarity) = self.tested(v)?;
        Some((cx.subject_of(value, &test)?, test, polarity))
    }

    /// The test `v` makes of a value: `isinstance(x, C)`, `hasattr(x, "name")`, or `x is None`
    /// / `is not None` (`==` / `!=`); with the outcome its truthiness means.
    fn tested(&self, v: VarId) -> Option<(VarId, GuardTest, bool)> {
        let cx = self.cx;
        let is_none = |v: &VarId| is_none(cx, v);
        match cx.def(v)? {
            InstKind::Call {
                callee_var: Some(c),
                args,
                kwargs,
                ..
            } if kwargs.is_empty() && args.len() == 2 => {
                let test = match cx.types.get(c) {
                    Some(Val::Ref(n)) if n == "builtins.isinstance" => {
                        let classes = cx.isinstance_classes.get(&args[1])?.clone();
                        let nominal = cx.project.nominal_classes(&classes);
                        GuardTest::IsInstance(crate::InstanceTest { classes, nominal })
                    }
                    Some(Val::Ref(n)) if n == "builtins.hasattr" => {
                        GuardTest::HasAttr(cx.shape.str_const(args[1])?.to_owned())
                    }
                    _ => return None,
                };
                Some((args[0], test, true))
            }
            InstKind::Compare { op, lhs, rhs, .. } => {
                let holds = match op {
                    CompareOpKind::Is | CompareOpKind::Eq => true,
                    CompareOpKind::IsNot | CompareOpKind::NotEq => false,
                    _ => return None,
                };
                let side = if is_none(rhs) {
                    lhs
                } else if is_none(lhs) {
                    rhs
                } else {
                    return None;
                };
                Some((*side, GuardTest::IsNone, holds))
            }
            _ => None,
        }
    }

    /// The [`PhiTest`] `v` is: a [`Self::tested`] test of a phi (through copies).
    fn phi_test(&mut self, v: VarId) -> Option<PhiTest> {
        let cx = self.cx;
        let (value, test, polarity) = self.tested(v)?;
        let (block, phi) = cx.phi(cx.shape.copy_root(value))?;
        if !self.phi_cells.take(phi.incoming.len()) {
            return None;
        }
        let mut edges = Vec::with_capacity(phi.incoming.len());
        for (pred, w) in &phi.incoming {
            let along = match cx.subject_of(*w, &test) {
                Some(s) => EdgeOutcome::Atom(self.intern(s, test.clone())),
                None => match self.classes.get(w).and_then(|c| c.decide(&test)) {
                    Some(outcome) => EdgeOutcome::Decided(outcome),
                    None => EdgeOutcome::Unknown,
                },
            };
            edges.push((*pred, along));
        }
        Some(PhiTest {
            block,
            polarity,
            edges,
        })
    }

    /// What `test` having outcome `outcome` says: what holds on every feasible edge into its
    /// phi along which the value can have that outcome. The phi's value is the one of the edge
    /// taken, and what held on that edge still holds, as no fact is killed. Nothing while an
    /// edge is not done (a loop's back edge).
    fn along_phi_edges(&self, test: &PhiTest, outcome: bool) -> FactSet {
        let Some(edges) = test
            .edges
            .iter()
            .map(|(pred, _)| self.edge(*pred, test.block))
            .collect::<Option<Vec<_>>>()
        else {
            return 0;
        };
        let mut all: Option<FactSet> = None;
        for (edge, (_, along)) in edges.into_iter().zip(&test.edges) {
            // An infeasible edge brings no value.
            let e = edge.unwrap_or(IMPOSSIBLE)
                | match *along {
                    EdgeOutcome::Decided(o) if o != outcome => IMPOSSIBLE,
                    EdgeOutcome::Atom(a) => fact(a, outcome),
                    EdgeOutcome::Decided(_) | EdgeOutcome::Unknown => 0,
                };
            if contradictory(e) {
                continue;
            }
            all = Some(all.map_or(e, |a| a & e));
        }
        all.unwrap_or(IMPOSSIBLE)
    }

    /// What `v` having truthiness `holds` says.
    fn decompose(&self, v: VarId, holds: bool, walk: &mut Decomposing) -> FactSet {
        self.decompose_at(v, holds, walk).0
    }

    /// [`Self::decompose`], with the lowest position in the walk's stack where it cut a cycle:
    /// a result that cut none below `v` is the same on every path to `v`, and is kept (a
    /// condition reaches the same phis through many paths: `c = c or not c`).
    fn decompose_at(&self, v: VarId, holds: bool, walk: &mut Decomposing) -> (FactSet, usize) {
        let mut out: FactSet = 0;
        if let Some(&a) = self.merged.get(&v) {
            out |= fact(a, holds);
        }
        if let Some(&(t, polarity)) = self.test_of.get(&v) {
            out |= fact(t, holds == polarity);
        }
        if holds && let Some(&a) = self.done_of.get(&v) {
            out |= fact(a, true);
        }
        if let Some(at) = walk.stack.iter().position(|w| *w == v) {
            return (out, at);
        }
        if let Some(&known) = walk.done.get(&(v, holds)) {
            return (known, usize::MAX);
        }
        let depth = walk.stack.len();
        walk.stack.push(v);
        let mut low = usize::MAX;
        let mut sub = |w: VarId, h: bool, walk: &mut Decomposing| {
            let (found, at) = self.decompose_at(w, h, walk);
            low = low.min(at);
            found
        };
        match self.cx.def(v) {
            Some(InstKind::Copy { src, .. }) => out |= sub(*src, holds, walk),
            Some(InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            }) => out |= sub(*operand, !holds, walk),
            Some(_) if self.phi_tests.contains_key(&v) => {
                let test = &self.phi_tests[&v];
                out |= self.along_phi_edges(test, holds == test.polarity);
            }
            _ => {
                // The phi has the value of the edge taken: what holds on every feasible edge
                // whose incoming value has this truthiness. A loop phi whose back edge is not
                // done yet says nothing more.
                if let Some((bb, phi)) = self.cx.phi(v)
                    && let Some(edges) = phi
                        .incoming
                        .iter()
                        .map(|(pred, _)| self.edge(*pred, bb))
                        .collect::<Option<Vec<_>>>()
                {
                    let mut all: Option<FactSet> = None;
                    for ((_, w), edge) in phi.incoming.iter().zip(edges) {
                        let Some(edge) = edge else {
                            continue;
                        };
                        let e = edge | sub(*w, holds, walk);
                        if contradictory(e) {
                            continue;
                        }
                        all = Some(all.map_or(e, |a| a & e));
                    }
                    // No edge gives this truthiness: impossible.
                    out |= all.unwrap_or(IMPOSSIBLE);
                }
            }
        }
        walk.stack.pop();
        if low >= depth {
            walk.done.insert((v, holds), out);
            low = usize::MAX;
        }
        (out, low)
    }

    /// What holds on the edge `from -> to`: `None` while `from` is not done, then `Some(None)`
    /// for an infeasible edge.
    fn edge(&self, from: BlockId, to: BlockId) -> Option<Option<FactSet>> {
        let out = self.edges[from.0 as usize].as_ref()?;
        Some(out.iter().find(|(t, _)| *t == to).and_then(|(_, e)| *e))
    }

    /// The facts at the entry of every block (`None`: not reached), in one pass in reverse
    /// postorder. Facts are never killed, so an edge back to a loop header carries at least
    /// what holds at the header: the merges may ignore the edges not done yet.
    fn solve(&mut self) -> Vec<Option<FactSet>> {
        let f = self.cx.f;
        let mut entry: Vec<Option<FactSet>> = vec![None; f.blocks.len()];
        for (i, &b) in self.cx.shape.rpo().iter().enumerate() {
            if i == 0 {
                entry[b.0 as usize] = Some(0);
            }
            let Some(cur) = entry[b.0 as usize] else {
                continue;
            };
            let block = f.block(b);
            let past = cur | self.finishing.get(b.0 as usize).copied().unwrap_or(0);
            let mut out: OutEdges = Vec::new();
            match &block.terminator {
                Terminator::Jump(t) => out.push((*t, Some(past))),
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } => {
                    let mut walk = Decomposing::default();
                    for (t, holds) in [(*then_bb, true), (*else_bb, false)] {
                        let e = past | self.decompose(*cond, holds, &mut walk);
                        out.push((t, (!contradictory(e)).then_some(e)));
                    }
                }
                _ => {}
            }
            if let Some(x) = block.exc_target {
                // An exception can leave before the branch: only what held on entry.
                out.retain(|(t, _)| *t != x);
                out.push((x, Some(cur)));
            }
            for (t, e) in &out {
                if let Some(e) = e {
                    let slot = &mut entry[t.0 as usize];
                    *slot = Some(slot.map_or(*e, |acc| acc & e));
                }
            }
            self.edges[b.0 as usize] = Some(out);
        }
        entry
    }
}
