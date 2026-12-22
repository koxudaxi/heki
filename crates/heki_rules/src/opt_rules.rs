//! Family 3 (`OPT101`–`OPT130`): `heki_soundness` candidates turned into diagnostics
//! (docs/fixes.md).
//!
//! Reported: candidates that are not `Disproved`, are profitable, and have proven cost
//! (`OptCandidate::is_reportable`). A diagnostic carries `fix` only when the rewrite is `Safe`;
//! whether it pays off for every input is the rule's `auto_fix_default` (`OPT101` / `OPT102`).
//! A report whose rewrite is not `Safe` has a premise it did not establish, so it is heuristic
//! whatever its rule's certainty (the proven reports are the rule's exact tier), and so
//! is a size-dependent one over a loop whose trip count the data does not decide
//! ([`TripCounts::open_record`]).
//!
//! `OPT112` / `OPT113` are Advisory-lane reports without a rewrite: they use the Advisory
//! receiver types (`heki_effect::TypeCtx`, PEP 484 annotations included), which the Soundness
//! lane never trusts.

use crate::eff_rules::DataOrigins;
use crate::mut_rules::{CallInst, site_call};
use crate::premises::{self, OpenCause, Told};
use crate::{CheckContext, FnSites, ModuleUnit};
use heki_ast::text::{KeyText, Text};
use heki_ast::{Place, Span, key_text, text};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord, TextEdit};
use heki_effect::consumption::is_unpacking;
use heki_effect::{Asker, Items, ProjectDecls, TypeCtx, Val, container_mutator, func_qualname};
use heki_ir::walk::{self, Answer, Budget, Closure, Def, FnShape, Use};
use heki_ir::{
    BlockId, BuiltinKind, CompareOpKind, ConstLiteral, FnIndex, FunctionId, Inst, InstKind,
    IrFunction, ItemOrigins, ItemSource, LoopBound, ModuleConstants, NaturalLoop, PhiNode,
    SMALL_MAX, SmallDisplay, Terminator, UnaryOpKind, VarId,
};
use heki_kb::EffectiveEcosystemKb;
use heki_soundness::{
    AnalysisOptions, OptCandidate, ProfitabilityTier, SafetyTier, analyze_module,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::ops::ControlFlow;
use std::path::Path;

/// The [`fix_note`] of a rewrite `heki check --fix` applies whenever its rule is selected.
const DEFAULT_FIX_NOTE: &str = " [safe fix: `heki check --fix` with the rule selected]";
/// The [`fix_note`] of a proven-safe rewrite heki applies under no option.
const BY_HAND_NOTE: &str = " [proven safe; rewrite it by hand]";

/// Suffix of the help saying what `--fix` does with one candidate.
fn fix_note(c: &OptCandidate) -> Text {
    match (c.verdict.tier, c.fix().is_some(), c.profitability) {
        (SafetyTier::Safe, true, ProfitabilityTier::Unconditional) => DEFAULT_FIX_NOTE.into(),
        (SafetyTier::Safe, true, ProfitabilityTier::SizeDependent) => {
            " [proven-safe suggestion: `heki check --fix` with the rule selected]".into()
        }
        (SafetyTier::Safe, false, _) => BY_HAND_NOTE.into(),
        // Reported candidates that are not safe are `Blocked`, which names its obligation.
        _ => c
            .verdict
            .blocker()
            .map(|b| text![" [not auto-fixable: ", b.describe(), "]"])
            .unwrap_or_default(),
    }
}

/// Takes the default fix off a report that became heuristic after its rule decided it
/// (`crate::cap_environment_reports`): the rewrite is still proven safe, and is left to the author.
pub(crate) fn withdraw_default_fix(d: &mut Diagnostic) {
    d.fix = None;
    // The check renders its reports before it caps them, and the places of a help are in the
    // report's own file: the rendered help stands for its pieces.
    if let Some(help) = &mut d.help
        && let Some(kept) = help.as_str().strip_suffix(DEFAULT_FIX_NOTE)
    {
        *help = format!("{kept}{BY_HAND_NOTE}").into();
    }
}

pub(crate) fn opt(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    opts: &AnalysisOptions,
    out: &mut Vec<Diagnostic>,
) {
    let any_enabled = heki_soundness::OptRule::ALL
        .iter()
        .any(|r| cx.enabled(r.code(), unit));
    if !any_enabled {
        return;
    }
    let mut trip_counts = TripCounts::new(cx, unit);
    let mut elements = ElementHashes::new(cx, unit);
    let module = (unit.input.path.as_path(), unit.analyzed_source());
    for c in analyze_module(unit.input.ir, module, cx.soundness, opts) {
        if !c.is_reportable() {
            continue;
        }
        let help: Text = match c.unhashed_elements.and_then(|(f, v)| elements.of(f, v)) {
            Some(ElementHash::Hash(class)) if fix_note(&c).contains(UNKNOWN_ELEMENTS) => format!(
                "{} [not auto-fixable: the elements of `{}` are `{class}` instances by the annotations, which hash, but the proof that building the `set` cannot raise does not take annotations as given]",
                c.help, c.target
            )
            .into(),
            Some(ElementHash::NoHash(class, why)) => format!(
                "no `set` can hold the elements of `{}`: they are `{class}` instances, which do not hash ({why}); keep a `set` of a hashable key of each element instead",
                c.target
            )
            .into(),
            Some(ElementHash::Hash(_)) | None => text![&c.help, fix_note(&c)],
        };
        let Some(d) = cx.emit(
            out,
            c.rule.code(),
            unit,
            c.span,
            &c.function,
            c.target.clone(),
            c.message.clone(),
            None,
            &[],
        ) else {
            // This `OPT` rule is not selected for the file.
            continue;
        };
        d.help = Some(help);
        // Asked only where it can change the tier or the records.
        let trips = (c.is_safe() || cx.open_premises)
            .then(|| trip_counts.open_record(&c))
            .flatten();
        let tier = premises::tier(c.rule.code(), c.is_safe() && trips.is_none());
        d.certainty = tier.at_most(d.certainty);
        if cx.open_premises && tier == Certainty::Heuristic {
            d.open_records = rewrite_open_records(&c, trips);
        }
        d.evidence = c.cost_evidence.clone().map(|cost| match c.verdict.tier {
            SafetyTier::Safe => format!("{cost}; established: {}", c.verdict.evidence()).into(),
            _ => cost.into(),
        });
        d.blocker = c.verdict.blocker().map(|b| b.describe());
        d.fix = c.fix().map(|edits| {
            edits
                .iter()
                .map(|e| TextEdit {
                    span: e.span,
                    replacement: e.replacement.clone(),
                })
                .collect()
        });
    }
}

/// The proof's words for a list whose element types it does not know
/// (`heki_soundness::obligations::Checker::zero_trip_safe`).
const UNKNOWN_ELEMENTS: &str = "element types are unknown";

/// What the Advisory lane knows of whether the elements of a list hash, where the proof
/// cannot tell (`OptCandidate::unhashed_elements`).
enum ElementHash {
    /// Every element is an instance of a class whose instances hash (the first one named).
    Hash(String),
    /// Some element is an instance of the class named, which does not hash, and why.
    NoHash(String, &'static str),
}

/// [`ElementHash`] of the lists of one module, the types of each function inferred once.
struct ElementHashes<'c, 'a> {
    cx: &'c CheckContext<'a>,
    unit: &'c crate::UnitRun<'c, 'a>,
    /// One for all the functions: those nested in one function each read its types.
    tcx: Option<TypeCtx<'c>>,
    types: FxHashMap<FunctionId, FxHashMap<VarId, Val>>,
}

impl<'c, 'a> ElementHashes<'c, 'a> {
    fn new(cx: &'c CheckContext<'a>, unit: &'c crate::UnitRun<'c, 'a>) -> Self {
        Self {
            cx,
            unit,
            tcx: None,
            types: FxHashMap::default(),
        }
    }

    /// Whether the elements of the list `list` of the function `f` hash, by the types of the
    /// values the function puts in it: the items of the display that makes it and each value
    /// `append` / `add` / `insert` adds. `None` when the list may hold anything else (it comes
    /// from elsewhere, a phi merges another list into it, it is handed to code that may fill
    /// it), or when the type of an element or whether it hashes is unknown.
    fn of(&mut self, f: FunctionId, list: VarId) -> Option<ElementHash> {
        let ir = self.unit.input.ir;
        let func = ir.functions.get(f.0 as usize)?;
        let shape = FnShape::new(func);
        let root = shape.copy_root(list);
        let mut values: Vec<VarId> = Vec::new();
        let alias = forward_aliases(func, &[root]);
        for bb in &func.blocks {
            // A phi of the list that merges in a value from elsewhere: the list may hold anything.
            let own = |phi: &PhiNode| phi.incoming.iter().all(|(_, v)| alias.contains(v));
            (bb.phis.iter().filter(|p| alias.contains(&p.dst)).all(own)).then_some(())?;
            for inst in &bb.insts {
                match &inst.kind {
                    // The proof asks only of lists and tuples, and a tuple display is small.
                    InstKind::AllocBuiltin { dst, elems, .. } if *dst == root => {
                        if func.starred.iter().any(|(d, _)| d == dst) {
                            return None;
                        }
                        values.extend(elems);
                    }
                    InstKind::MethodCall {
                        recv, method, args, ..
                    } if alias.contains(recv) => match method.as_str() {
                        "append" | "add" | "insert" => values.push(*args.last()?),
                        m if READING_METHODS.contains(&m) => {}
                        _ => return None,
                    },
                    InstKind::Copy { .. }
                    | InstKind::Compare { .. }
                    | InstKind::MakeIter { .. } => {}
                    k if k.operands().iter().any(|v| alias.contains(v)) => return None,
                    _ => {}
                }
            }
        }
        let defined = func
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| matches!(&i.kind, InstKind::AllocBuiltin { dst, .. } if *dst == root));
        if !defined || values.is_empty() {
            return None;
        }
        let (cx, unit) = (self.cx, self.unit);
        let tcx = self.tcx.get_or_insert_with(|| unit.type_ctx(cx));
        let types = (self.types.entry(f)).or_insert_with(|| tcx.infer(func));
        let mut hashing = None;
        for v in values {
            let value = types.get(&v)?;
            let classes = value.closed().instance_classes();
            if classes.is_empty() {
                return None;
            }
            for class in classes {
                match class_hashes(cx.decls, class)? {
                    // A candidate warns of objects that do not hash; it does not say all do.
                    Ok(()) if matches!(value, Val::Open(_)) => return None,
                    Ok(()) => {
                        hashing.get_or_insert_with(|| short_class(class));
                    }
                    Err(why) => return Some(ElementHash::NoHash(short_class(class), why)),
                }
            }
        }
        hashing.map(ElementHash::Hash)
    }
}

/// Whether the instances of `class` hash (`Err` says why not), `None` when heki does not know:
/// a builtin by its type, a project class by [`ProjectDecls::instances_hash`].
fn class_hashes(decls: &ProjectDecls, class: &str) -> Option<Result<(), &'static str>> {
    const UNHASHABLE: &[&str] = &[
        "builtins.list",
        "builtins.dict",
        "builtins.set",
        "builtins.bytearray",
    ];
    if UNHASHABLE.contains(&class) {
        return Some(Err("a mutable builtin container"));
    }
    if HASHABLE.contains(&class) {
        return Some(Ok(()));
    }
    if !decls.is_project_class(class) {
        return None;
    }
    match decls.instances_hash(class)? {
        true => Some(Ok(())),
        false => Some(Err(
            "a class that sets `__hash__` to `None`: it defines `__eq__` without `__hash__`, or it is a `@dataclass` with `eq` on that is not frozen",
        )),
    }
}

/// The last component of the fqn `class`, as the help names it.
fn short_class(class: &str) -> String {
    class.rsplit('.').next().unwrap_or(class).to_owned()
}

/// Why an `OPT` rewrite's heuristic report is not exact: "Rewrite proven safe" open, once for each
/// obligation of its verdict that is not established, and `trips`, the record of "Trip count
/// open", a condition that is no premise ([`TripCounts::open_record`]). The other premises hold
/// for every report: its sites are in loops and carry the value around them
/// (`heki_soundness::opt_rules::find_sites`), and it reports only a value whose builtin type its
/// construction establishes (`OptCandidate::is_reportable`; for `OPT130`, a call of the builtin
/// constructor, the only call a site is).
fn rewrite_open_records(c: &OptCandidate, trips: Option<OpenRecord>) -> Vec<OpenRecord> {
    // The A1 hazard that blocks a verdict on its own is an obligation of every candidate too.
    debug_assert!(
        c.is_safe() || c.verdict.obligations.iter().any(|o| !o.is_established()),
        "a rewrite that is not proven safe names an obligation"
    );
    let obligations = c
        .verdict
        .obligations
        .iter()
        .filter(|o| !o.is_established())
        .map(|o| {
            premises::obligation_cause(o.kind)
                .open_at(None, Some(o.describe().as_str().to_owned()))
                .into()
        });
    obligations.chain(trips).collect()
}

/// "Trip count open" for the loops of one module's size-dependent rewrites (Safety ×
/// Profitability): the type context, the items' origins, and a walk budget
/// for each function, made when a rewrite first asks.
struct TripCounts<'a, 'c> {
    cx: &'c CheckContext<'a>,
    unit: &'c crate::UnitRun<'c, 'a>,
    tcx: Option<TypeCtx<'c>>,
    origins: ItemOrigins<'c>,
    budgets: FxHashMap<FunctionId, Budget>,
}

impl<'a, 'c> TripCounts<'a, 'c> {
    fn new(cx: &'c CheckContext<'a>, unit: &'c crate::UnitRun<'c, 'a>) -> Self {
        Self {
            cx,
            unit,
            tcx: None,
            origins: ItemOrigins::new(unit.input.ir),
            budgets: FxHashMap::default(),
        }
    }

    /// Why the data does not decide the trip count of the loop `c` pays off over, as the record
    /// of "Trip count open"; `None` when it does, or when `c` pays off from one iteration
    /// (`OPT101`, `OPT102`). The code fixes or caps the count (`OptCandidate::fixed_trips`), or the
    /// loop's items are not the data's as `EFF102`'s "Origin" establishes them
    /// ([`DataOrigins::of_loop_items`]): a loop over a receiver's attribute, a project function's
    /// result, or `range` of a configured number runs as many times as the program's structure
    /// has parts, however large the input, and the rewrite pays off only with a large count.
    fn open_record(&mut self, c: &OptCandidate) -> Option<OpenRecord> {
        let (f, li) = c.trip_loop?;
        if let Some(trips) = c.fixed_trips {
            let at_most = (trips.at_most()).map(|n| format!("the loop runs at most {n} times"));
            return Some(premises::TRIP_COUNT_FIXED.open_at(None, at_most));
        }
        let (cx, unit) = (self.cx, self.unit);
        let tcx = self.tcx.get_or_insert_with(|| unit.type_ctx(cx));
        let ir = unit.input.ir;
        let budget = self.budgets.entry(f).or_insert_with(|| {
            Budget::of_function(
                "heki_rules::opt_rules::TripCounts::open_record",
                ir.function(f),
            )
        });
        let origin = DataOrigins::of_loop_items(tcx, &self.origins, budget, (f, li)).err()?;
        Some(premises::trip_count_cause(origin).open_at(None, None))
    }
}

// ============================================================================= loop sizes

/// The Advisory lane's view of loop and container sizes: the shared IR facts
/// (`heki_ir::FnIndex`: displays of this function, this module's constants, loop trip counts),
/// extended to the small displays of other modules' globals and of attributes, which only the
/// declarations know (`ProjectDecls::small_global`, `class_constant_display` and `small_attr`,
/// read through the recorded declarations so that the language server re-checks a reader when
/// they change).
pub(crate) struct Sizes<'a, 'c> {
    cx: &'c CheckContext<'a>,
    tcx: &'c TypeCtx<'a>,
    /// Receiver types for attribute loads and calls, as the caller inferred them. Empty: the
    /// function's own, inferred when a load or a call first asks ([`Self::types`]), so that
    /// every rule reading the sizes resolves `self.TABLES` or a call's result alike.
    given: &'c FxHashMap<VarId, Val>,
    inferred: OnceCell<FxHashMap<VarId, Val>>,
    pub ix: FnIndex<'c>,
    /// Some display the module's own code fixes may grow in another module
    /// (`CheckContext::fixed_constants`): the IR's fixed trip counts are decided again.
    withheld: bool,
    /// Which attributes fix a trip count ([`Self::stored_attr_trips`]).
    attr_trips: AttrDisplays,
}

impl<'a, 'c> Sizes<'a, 'c> {
    /// `constants`: the module's constants the project leaves fixed
    /// (`CheckContext::fixed_constants`).
    pub(crate) fn new(
        cx: &'c CheckContext<'a>,
        tcx: &'c TypeCtx<'a>,
        types: &'c FxHashMap<VarId, Val>,
        shape: FnShape<'c>,
        unit: &'c ModuleUnit<'_>,
        constants: &'c ModuleConstants,
    ) -> Self {
        Self::of(cx, tcx, types, shape, constants, withholds(unit, constants))
    }

    fn of(
        cx: &'c CheckContext<'a>,
        tcx: &'c TypeCtx<'a>,
        types: &'c FxHashMap<VarId, Val>,
        shape: FnShape<'c>,
        constants: &'c ModuleConstants,
        withheld: bool,
    ) -> Self {
        let ix = FnIndex::with_shape(shape, constants);
        Self {
            cx,
            tcx,
            given: types,
            inferred: OnceCell::new(),
            ix: if withheld { ix.redeciding_trips() } else { ix },
            withheld,
            attr_trips: AttrDisplays::Constant,
        }
    }

    /// These sizes for `OPT112`, a heuristic rule: a loop over an attribute is fixed also by
    /// the small displays its class family only ever stores ([`AttrDisplays::Stored`]), as its
    /// containers are (a class-level list each subclass binds again).
    pub(crate) fn stored_attr_trips(mut self) -> Self {
        self.attr_trips = AttrDisplays::Stored;
        self
    }

    /// The receiver types of the function's values ([`Self::given`]).
    fn types(&self) -> &FxHashMap<VarId, Val> {
        if !self.given.is_empty() {
            return self.given;
        }
        self.inferred.get_or_init(|| self.tcx.infer(self.ix.f))
    }

    /// A data-sized loop: its trip count is not fixed by the code (`LoopBound::Unbounded`, the
    /// IR's verdict, or a fixed count from a module display another module may grow), and it
    /// does not iterate a small display of another module or an attribute (or a builtin
    /// wrapper of one: `enumerate(PREFIXES)`), here or where the function creating this one
    /// evaluates the iterable it passes (a generator expression's, asked through `creators`).
    ///
    /// A loop that goes round otherwise only on the `None` of calls whose every function returns
    /// `None` only after a catch of its own ([`NaturalLoop::none_retries`],
    /// `TypeCtx::none_only_after_a_catch`) retries, as one whose body catches does.
    pub(crate) fn data_sized(&self, lp: &NaturalLoop, creators: &Creators<'_, '_>) -> bool {
        let decided_again = match lp.bound {
            LoopBound::Unbounded => !self.retries_on_none(lp),
            LoopBound::ConstSmall(_) => self.withheld,
            LoopBound::RetryPattern | LoopBound::DaemonPolling => false,
        };
        decided_again
            && self
                .ix
                .fixed_trip(lp, &mut |inst| self.leaf_len(inst), SMALL_MAX)
                .is_none()
            && self.passed_trip(lp, creators).is_none()
    }

    /// Whether `lp` goes round only after a statement raised, here or in a function returning
    /// the `None` it tests ([`NaturalLoop::none_retries`]): the value of a call, or of the
    /// `await` of one.
    fn retries_on_none(&self, lp: &NaturalLoop) -> bool {
        let shape = &self.ix.shape;
        !lp.none_retries.is_empty()
            && lp.none_retries.iter().all(|&tested| {
                let (made, awaited) = match shape.inst(tested).map(|i| &i.kind) {
                    Some(InstKind::Await { value, .. }) => (shape.copy_root(*value), true),
                    _ => (tested, false),
                };
                (shape.inst(made))
                    .and_then(|inst| CallInst::of(&inst.kind))
                    .is_some_and(|call| {
                        let callee = call.callee(self.tcx, self.types());
                        self.tcx.none_only_after_a_catch(&callee, awaited)
                    })
            })
    }

    /// How many items a load of a global or an attribute gives, when the declarations fix it
    /// and this function does not grow it, an attribute keeping for good the length
    /// construction checked (`TypeCtx::held_attr_len`), or a call at most, when the code fixes it
    /// (`TypeCtx::fixed_call_items`).
    fn leaf_len(&self, inst: &Inst) -> Option<u32> {
        if let InstKind::Call { .. } | InstKind::MethodCall { .. } = inst.kind {
            return self
                .tcx
                .fixed_call_items(self.types(), &|v| self.ix.shape.inst(v), inst);
        }
        let len = (self.leaf_display(inst, self.attr_trips).map(|d| d.len))
            .or_else(|| self.tcx.held_attr_len(self.types(), inst))?;
        self.ix.load_unchanged(inst.kind.dst()?).then_some(len)
    }

    /// How many items a load or a call gives at most, for the exact tier of the size rules:
    /// [`Self::leaf_len`], and a length constructing the instance checked
    /// (`TypeCtx::validated_attr_len`), which leaves the loop open to growth after construction.
    pub(crate) fn capped_len(&self, inst: &Inst) -> Option<u32> {
        (self.leaf_len(inst)).or_else(|| self.tcx.validated_attr_len(self.types(), inst))
    }

    /// The trip count of a loop over the iterable this function receives from the one creating
    /// it (`.0` of a generator expression, or of a comprehension before 3.12), as the creator
    /// sees that iterable.
    fn passed_trip(&self, lp: &NaturalLoop, creators: &Creators<'_, '_>) -> Option<u32> {
        let f = self.ix.f;
        let (creator, iterable) = f.passed_from?;
        let it = self.ix.loop_iterable(lp)?;
        (f.var_name(it) == Some(".0")).then_some(())?;
        creators.trip(creator, iterable)
    }

    /// The loop of a builtin calling a callable once per item (`map(f, xs)`, `sorted(xs,
    /// key=f)`) at `call` is data-sized: no iterable it takes the items from yields a number
    /// of items the code fixes, as for a `for` loop's iterable (`max(a, b, key=f)` compares
    /// two values).
    pub(crate) fn items_data_sized(&self, call: &Inst, items: &Items) -> bool {
        CallInst::of(&call.kind).is_some_and(|call| match items {
            Items::Args(positions) => {
                !positions.is_empty()
                    && positions.iter().all(|p| {
                        call.args
                            .get(usize::from(*p))
                            .is_some_and(|it| !self.fixed_items(*it))
                    })
            }
            Items::Receiver => call.recv.is_some_and(|(it, _)| !self.fixed_items(it)),
            Items::Unpacked => true,
        })
    }

    /// Iterating `it` yields a number of items the code fixes (`FnIndex::iter_bound`): also a
    /// small display of another module or an attribute, or a builtin wrapper of one.
    fn fixed_items(&self, it: VarId) -> bool {
        self.ix
            .iter_bound(it, &mut |inst| self.leaf_len(inst))
            .is_some()
    }

    /// `var` is a small display of `kinds` for its whole life: built in this function or bound
    /// to a constant of this module (`FnIndex::container_bound`), or a small global of another
    /// module or attribute display (`Self::leaf_display`) that this function does not grow.
    pub(crate) fn small_container(&self, var: VarId, kinds: &[BuiltinKind]) -> bool {
        if self.ix.container_bound(var).is_some() {
            return true;
        }
        let v = self.ix.shape.copy_root(var);
        self.ix
            .shape
            .inst(v)
            .and_then(|inst| self.leaf_display(inst, AttrDisplays::Stored))
            .is_some_and(|d| d.is_of(kinds) && self.ix.load_unchanged(v))
    }

    /// What an imported name loaded into `var` refers to (`consts` of `from pkg import
    /// consts`), without type inference.
    fn imported(&self, var: VarId) -> Option<Val> {
        let inst = self.ix.shape.inst(var)?;
        Some(Val::Ref(self.cx.decls.canonical(self.import_of(inst)?)))
    }

    /// The fqn an imported name `inst` loads names, as this module's imports bind it: a load
    /// of a name nothing else in the module binds ([`ModuleDecls::fixed_import`]), or in a
    /// module body a copy of its `Import`.
    fn import_of(&self, inst: &Inst) -> Option<&str> {
        match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                self.tcx.module.fixed_import(name).map(String::as_str)
            }
            InstKind::Import { .. } => self.tcx.import_target(inst.span),
            _ => None,
        }
    }

    /// The small display a load of a global or an attribute gives, by the declarations: a
    /// module global (`NAME`, an imported `NAME`, `module.NAME`) or an attribute of a class or
    /// its instances, as `attrs` reads it.
    fn leaf_display(&self, inst: &Inst, attrs: AttrDisplays) -> Option<SmallDisplay> {
        let decls = self.cx.decls;
        match &inst.kind {
            InstKind::LoadGlobal { name, .. } | InstKind::LoadName { name, .. } => {
                let fqn = match self.tcx.module.imports.get(name) {
                    Some(_) => self.import_of(inst)?.to_owned(),
                    None => format!("{}.{name}", self.tcx.module_name()),
                };
                decls.small_global(&fqn, self.tcx.asker()).cloned()
            }
            InstKind::Import { .. } => {
                (decls.small_global(self.import_of(inst)?, self.tcx.asker())).cloned()
            }
            InstKind::AttrLoad { obj, attr, .. } => {
                let of_class = |class: &str| match attrs {
                    AttrDisplays::Constant => {
                        decls.class_constant_display(class, attr, self.tcx.asker())
                    }
                    AttrDisplays::Stored => decls.small_attr(class, attr),
                };
                match self
                    .types()
                    .get(obj)
                    .cloned()
                    .or_else(|| self.imported(*obj))
                {
                    // A class attribute read through the class (`cls.order`).
                    Some(Val::Ref(class) | Val::Class(class)) if decls.is_project_class(&class) => {
                        of_class(&class)
                    }
                    Some(Val::Ref(module)) => {
                        let fqn = format!("{module}.{attr}");
                        decls.small_global(&fqn, self.tcx.asker()).cloned()
                    }
                    Some(Val::Inst(class, _)) => of_class(&class),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Which displays [`Sizes::leaf_display`] reads in an attribute.
#[derive(Clone, Copy)]
enum AttrDisplays {
    /// A tuple or a string a class body binds and no code stores
    /// (`ProjectDecls::class_constant_display`): it fixes a trip count of the exact rules.
    Constant,
    /// What the class family only ever stores, small displays none of its methods grows
    /// (`ProjectDecls::small_attr`, `self.preferred = [",", ";"]`): a container `OPT112` takes
    /// for small, and a loop it takes for fixed.
    Stored,
}

/// `constants` (`CheckContext::fixed_constants`) lack a display of the module's own constants,
/// which another module may grow.
fn withholds(unit: &ModuleUnit<'_>, constants: &ModuleConstants) -> bool {
    constants.displays.len() != unit.input.ir.constants.displays.len()
}

/// The functions of a module that create child scopes, as one rule run over the module sees
/// the iterables they pass ([`Sizes::passed_trip`]): a view of each creator, built once, and
/// the trip count of a loop over each iterable, however many child scopes receive it.
pub(crate) struct Creators<'a, 'c> {
    cx: &'c CheckContext<'a>,
    tcx: &'c TypeCtx<'a>,
    /// An empty map: each creator's view infers its own types when it first asks.
    untyped: &'c FxHashMap<VarId, Val>,
    constants: &'c ModuleConstants,
    withheld: bool,
    /// Which attributes fix a trip count in each view ([`Sizes::stored_attr_trips`]).
    attr_trips: AttrDisplays,
    views: RefCell<FxHashMap<FunctionId, Sizes<'a, 'c>>>,
    trips: RefCell<FxHashMap<(FunctionId, VarId), Option<u32>>>,
}

impl<'a, 'c> Creators<'a, 'c> {
    /// `constants`: the module's constants the project leaves fixed
    /// (`CheckContext::fixed_constants`); `untyped`: an empty map.
    pub(crate) fn new(
        cx: &'c CheckContext<'a>,
        tcx: &'c TypeCtx<'a>,
        untyped: &'c FxHashMap<VarId, Val>,
        unit: &ModuleUnit<'_>,
        constants: &'c ModuleConstants,
    ) -> Self {
        Self {
            cx,
            tcx,
            untyped,
            constants,
            withheld: withholds(unit, constants),
            attr_trips: AttrDisplays::Constant,
            views: RefCell::default(),
            trips: RefCell::default(),
        }
    }

    /// These creators for `OPT112`, whose views read the attributes as its own sizes do
    /// ([`Sizes::stored_attr_trips`]): a generator over a class-level list is as fixed as a
    /// `for` loop over it.
    pub(crate) fn stored_attr_trips(mut self) -> Self {
        self.attr_trips = AttrDisplays::Stored;
        self
    }

    /// The trip count of a loop over `iterable`, a value of the function `creator`, as a view of
    /// `creator` that has answered nothing else gives it (`FnIndex::iter_bound_alone`).
    fn trip(&self, creator: FunctionId, iterable: VarId) -> Option<u32> {
        if let Some(known) = self.trips.borrow().get(&(creator, iterable)) {
            return *known;
        }
        let mut views = self.views.borrow_mut();
        let outer: &Sizes<'a, 'c> = views.entry(creator).or_insert_with(|| Sizes {
            attr_trips: self.attr_trips,
            ..Sizes::of(
                self.cx,
                self.tcx,
                self.untyped,
                FnShape::new(self.tcx.ir().function(creator)),
                self.constants,
                self.withheld,
            )
        });
        let trip = outer
            .ix
            .iter_bound_alone(iterable, &mut |inst| outer.leaf_len(inst));
        self.trips.borrow_mut().insert((creator, iterable), trip);
        trip
    }
}

// ==================================================================================== OPT112

/// `list` methods that scan the whole list.
const LINEAR_LIST_METHODS: &[&str] = &["index", "remove", "count"];

/// The small displays a `list` receiver may be.
const LIST: &[BuiltinKind] = &[BuiltinKind::List];

/// `OPT112`: `list.index()` / `list.remove()` / `list.count()` run again on every iteration of
/// a data-sized loop, on a list that outlives the iteration (Advisory lane).
pub(crate) fn opt112(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    if !cx.enabled("OPT112", unit) {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let no_types = FxHashMap::default();
    let constants = cx.fixed_constants(unit);
    let sites = std::cell::OnceCell::new();
    let creators = Creators::new(cx, &tcx, &no_types, unit, &constants).stored_attr_trips();
    for f in &unit.input.ir.functions {
        let shape = FnShape::new(f);
        // `index(x, start)` scans from a position, usually one that advances (a linear walk).
        let calls: Vec<(BlockId, Span, VarId, &str)> = f
            .blocks
            .iter()
            .filter(|b| shape.loop_depth(b.id) > 0)
            .flat_map(|b| {
                b.insts.iter().filter_map(move |i| match &i.kind {
                    InstKind::MethodCall {
                        recv, method, args, ..
                    } if LINEAR_LIST_METHODS.contains(&method.as_str()) && args.len() == 1 => {
                        Some((b.id, i.span, *recv, method.as_str()))
                    }
                    _ => None,
                })
            })
            .collect();
        if f.is_class_body || calls.is_empty() {
            continue;
        }
        let types = tcx.infer(f);
        let of_f = || (sites.get_or_init(|| cx.sites_by_span(unit))).of(func_qualname(f));
        let sizes = Sizes::new(cx, &tcx, &types, shape, unit, &constants).stored_attr_trips();
        let defs = Defs::new(&sizes.ix.shape);
        for (bb, span, recv, method) in calls {
            // Only a receiver that is certainly a builtin `list` (`set.remove`, `str.index`, a
            // project class's `remove`, or an unknown type are not linear scans of a list).
            let held = types.get(&recv).map(Val::closed);
            let is_list = matches!(held, Some(Val::Inst(t, _)) if t == "builtins.list");
            // A data-sized loop (not a small constant range or display, a retry, or daemon
            // polling) runs the call again on the same list.
            let hot: Vec<&NaturalLoop> = f
                .loops
                .iter()
                .filter(|lp| {
                    defs.shape.in_body(lp, bb)
                        && runs_again(defs.shape, lp, bb)
                        && sizes.ix.lives_across(lp, recv)
                        && sizes.data_sized(lp, &creators)
                })
                .collect();
            if !is_list || hot.is_empty() || sizes.small_container(recv, LIST) {
                continue;
            }
            let target: KeyText = match defs.receiver_name(recv) {
                Some(name) => name.into(),
                None => {
                    let call = slice(unit.analyzed_source(), span);
                    let head = (call.split_once(&format!(".{method}("))).map_or(call, |(h, _)| h);
                    let head = Span {
                        start: span.start,
                        end: span.start + head.len() as u32,
                    };
                    KeyText::excerpt(Place::new(&unit.input.path, head))
                }
            };
            // The advice holds for what the loop does with the list: removals can wait for
            // the end of the loop only when it reads the list nowhere else, and an index or a
            // count built before the loop stays right only while the loop does not change it.
            let use_of = ListUse::new(&defs, &hot, recv);
            let changed = use_of.changed() || use_of.handed_to_mutator(cx, (&tcx, &types), of_f());
            let advice: Text = match method {
                "index" if changed => {
                    "the loop changes the list, so keep a `dict` (value → index) up to date with each change".into()
                }
                "index" => "build a `dict` (value → index) or a `set` once before the loop".into(),
                "remove" if use_of.read_besides_removals() => {
                    "the loop reads the list after each removal, so keep its values in a `set` or a `dict` (`dict.fromkeys(...)` keeps their order) and delete them from it".into()
                }
                "remove" => {
                    "collect the values to drop in a `set` and rebuild the list once with a comprehension".into()
                }
                _ if changed => text![
                    "the loop changes the list, so keep a `collections.Counter(",
                    target.clone(),
                    ")` up to date with each change"
                ],
                _ => text![
                    "count once before the loop with `collections.Counter(",
                    target.clone(),
                    ")`"
                ],
            };
            let message = text![
                "`",
                target.clone(),
                format!(".{method}()` scans the list each time it runs in the loop")
            ];
            if let Some(d) = cx.emit(
                out,
                "OPT112",
                unit,
                span,
                heki_effect::func_qualname(f),
                target,
                message,
                None,
                &[],
            ) {
                d.help = Some(advice);
            }
        }
    }
}

/// What the loops running an `OPT112` call again do with its list (the receiver `list`).
struct ListUse<'d, 'a> {
    defs: &'d Defs<'a>,
    /// The blocks of those loops.
    blocks: FxHashSet<BlockId>,
    /// Their iterables.
    iterables: Vec<VarId>,
    /// Copies and phis of the value the receiver copies.
    alias: FxHashSet<VarId>,
    /// The receiver's source form (`items`, `self.items`): loads of the same name or path.
    name: Option<String>,
}

impl<'d, 'a> ListUse<'d, 'a> {
    fn new(defs: &'d Defs<'a>, hot: &[&NaturalLoop], list: VarId) -> Self {
        let root = defs.shape.copy_root(list);
        Self {
            defs,
            blocks: hot.iter().flat_map(|lp| lp.body.iter().copied()).collect(),
            iterables: hot
                .iter()
                .filter_map(|lp| Some(defs.iterables.get(&defs.next_of(lp)?.1)?.0))
                .collect(),
            alias: forward_aliases(defs.f, &[root]),
            name: defs.receiver_name(list),
        }
    }

    /// Whether `var` holds the list.
    fn is_list(&self, var: VarId) -> bool {
        self.alias.contains(&var)
            || self.name.is_some() && self.defs.receiver_name(var) == self.name
    }

    fn insts(&self) -> impl Iterator<Item = &'a Inst> + '_ {
        self.blocks
            .iter()
            .flat_map(|b| &self.defs.f.block(*b).insts)
    }

    /// Whether the loops change the list in place: a mutating method, an item assignment or
    /// deletion, an augmented assignment.
    fn changed(&self) -> bool {
        self.insts().any(|i| match &i.kind {
            InstKind::MethodCall { recv, method, .. } => {
                self.is_list(*recv) && container_mutator(method)
            }
            InstKind::SubscriptStore { obj, .. } | InstKind::SubscriptDelete { obj, .. } => {
                self.is_list(*obj)
            }
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } => self.is_list(*lhs),
            _ => false,
        })
    }

    /// Whether the loops hand the list to a project function that changes that parameter in
    /// place (its summary's `mutates_params`), itself or through further calls ([`site_call`]).
    fn handed_to_mutator(
        &self,
        cx: &CheckContext<'_>,
        (tcx, types): (&TypeCtx<'_>, &FxHashMap<VarId, Val>),
        sites: FnSites<'_, 'a>,
    ) -> bool {
        let def = |v| self.defs.insts.get(&v).map(|(_, i)| *i);
        self.insts().any(|i| {
            let slots = tcx.own_slots(&i.kind, &def, types);
            let call = site_call(&def, sites, i, false);
            call.iter()
                .flat_map(|c| c.bound_arguments(cx, slots))
                .any(|(_, summary, pos, v)| {
                    pos < 64 && summary.mutates_params & (1u64 << pos) != 0 && self.is_list(v)
                })
        })
    }

    /// Whether the loops read the list other than by removing values from it: they iterate it,
    /// test it, pass it on, or read its items. A membership test of a value they remove
    /// (`if x in items: items.remove(x)`) only guards the removal.
    fn read_besides_removals(&self) -> bool {
        let removal = |kind: &InstKind| match kind {
            InstKind::MethodCall {
                recv, method, args, ..
            } if method == "remove" && self.is_list(*recv) => args.first().copied(),
            _ => None,
        };
        let removed: FxHashSet<VarId> = self.insts().filter_map(|i| removal(&i.kind)).collect();
        if self.iterables.iter().any(|v| self.is_list(*v)) {
            return true;
        }
        let reads = self.insts().any(|i| {
            let allowed = match &i.kind {
                InstKind::Copy { .. } => true,
                InstKind::Compare {
                    op: CompareOpKind::In | CompareOpKind::NotIn,
                    lhs,
                    ..
                } => removed.contains(lhs),
                kind => removal(kind).is_some(),
            };
            let operands = i.kind.operands();
            match &i.kind {
                // The receiver of a removal; its value must not be the list.
                _ if allowed && removal(&i.kind).is_some() => {
                    operands[1..].iter().any(|v| self.is_list(*v))
                }
                _ if allowed => false,
                _ => operands.iter().any(|v| self.is_list(*v)),
            }
        });
        reads
            || self.blocks.iter().any(|b| {
                matches!(self.defs.f.block(*b).terminator,
                    Terminator::Branch { cond: v, .. }
                    | Terminator::Return(Some(v))
                    | Terminator::Raise(Some(v)) if self.is_list(v))
            })
    }
}

/// Whether block `bb` of loop `lp` can run again in the same run of the loop: the loop header
/// is reachable from its normal successors without leaving the loop. A block that returns,
/// raises, or `break`s on every path runs once.
fn runs_again(shape: &FnShape<'_>, lp: &NaturalLoop, bb: BlockId) -> bool {
    let f = shape.f;
    let mut seen = FxHashSet::default();
    let mut stack = f.block(bb).terminator.successors();
    while let Some(b) = stack.pop() {
        if b == lp.header {
            return true;
        }
        if shape.in_body(lp, b) && seen.insert(b) {
            stack.extend(f.block(b).terminator.successors());
        }
    }
    false
}

/// `roots` plus every variable that may hold the same value: `Copy` results and phis with
/// such an input.
fn forward_aliases(f: &IrFunction, roots: &[VarId]) -> FxHashSet<VarId> {
    let mut alias: FxHashSet<VarId> = roots.iter().copied().collect();
    loop {
        let before = alias.len();
        for bb in &f.blocks {
            for phi in &bb.phis {
                if phi.incoming.iter().any(|(_, v)| alias.contains(v)) {
                    alias.insert(phi.dst);
                }
            }
            for inst in &bb.insts {
                if let InstKind::Copy { dst, src } = &inst.kind
                    && alias.contains(src)
                {
                    alias.insert(*dst);
                }
            }
        }
        if alias.len() == before {
            return alias;
        }
    }
}

/// Source text of `span`.
fn slice(source: &str, span: Span) -> &str {
    source
        .get(span.start as usize..span.end as usize)
        .unwrap_or_default()
}

/// Defining instruction or phi of every variable of one function, with its block.
struct Defs<'a> {
    f: &'a IrFunction,
    shape: &'a FnShape<'a>,
    insts: FxHashMap<VarId, (BlockId, &'a Inst)>,
    phis: FxHashMap<VarId, (BlockId, &'a PhiNode)>,
    /// `MakeIter` results: the iterable and its span.
    iterables: FxHashMap<VarId, (VarId, Span)>,
}

impl<'a> Defs<'a> {
    fn new(shape: &'a FnShape<'a>) -> Self {
        let f = shape.f;
        let mut insts = FxHashMap::default();
        let mut phis = FxHashMap::default();
        let mut iterables = FxHashMap::default();
        for bb in &f.blocks {
            for phi in &bb.phis {
                phis.insert(phi.dst, (bb.id, phi));
            }
            for inst in &bb.insts {
                if let InstKind::MakeIter { dst, iterable, .. } = &inst.kind {
                    iterables.insert(*dst, (*iterable, inst.span));
                }
                if let Some(d) = inst.kind.dst() {
                    insts.insert(d, (bb.id, inst));
                }
            }
        }
        Self {
            f,
            shape,
            insts,
            phis,
            iterables,
        }
    }

    fn kind(&self, var: VarId) -> Option<&'a InstKind> {
        self.insts.get(&var).map(|(_, i)| &i.kind)
    }

    /// Source form of a receiver: `items`, `self.items`, `config.names`.
    fn receiver_name(&self, var: VarId) -> Option<String> {
        match self.kind(var) {
            Some(InstKind::AttrLoad { obj, attr, .. }) => {
                Some(format!("{}.{attr}", self.receiver_name(*obj)?))
            }
            _ => self
                .f
                .var_name(var)
                .filter(|n| !n.starts_with('.'))
                .map(str::to_owned),
        }
    }

    // ------------------------------------------------------------------------------ OPT113

    /// The `for` loop `lp`, `f.loops[index]` (its header advances an iterator); `None` for a
    /// `while` loop.
    fn for_loop(&self, index: usize, lp: &'a NaturalLoop) -> Option<ForLoop<'a>> {
        let (elem, iter) = self.next_of(lp)?;
        let &(iterable, iter_span) = self.iterables.get(&iter)?;
        Some(ForLoop {
            lp,
            index,
            iter_span,
            iterable,
            element: self.derived(elem),
        })
    }

    /// The `IterNext` of the `for` loop `lp`: its element and iterator.
    fn next_of(&self, lp: &NaturalLoop) -> Option<(VarId, VarId)> {
        self.f
            .block(lp.header)
            .insts
            .iter()
            .find_map(|i| match &i.kind {
                InstKind::IterNext { dst, iter, .. } => Some((*dst, *iter)),
                _ => None,
            })
    }

    /// `elem` and the values derived from it: copies, unpacked components and constant-key
    /// subscripts (`a[0]`, `a["k"]`), attribute loads (`a.k`, `a.x.y`).
    fn derived(&self, elem: VarId) -> FxHashSet<VarId> {
        let mut set = FxHashSet::default();
        set.insert(elem);
        loop {
            let before = set.len();
            for inst in self.f.blocks.iter().flat_map(|b| &b.insts) {
                let derived = match &inst.kind {
                    InstKind::Copy { dst, src: obj } | InstKind::AttrLoad { dst, obj, .. } => {
                        set.contains(obj).then_some(*dst)
                    }
                    InstKind::SubscriptLoad {
                        dst, obj, index, ..
                    } => (set.contains(obj)
                        && matches!(
                            self.kind(*index),
                            Some(InstKind::Const {
                                literal: ConstLiteral::Int(_) | ConstLiteral::Str(_),
                                ..
                            })
                        ))
                    .then_some(*dst),
                    _ => None,
                };
                set.extend(derived);
            }
            if set.len() == before {
                return set;
            }
        }
    }

    /// Whether `var` (the iterable of the loop headed by `inner`) is computed, inside `lp`,
    /// from the element of a loop around `inner` (`lp` or one nested in it): `for b in
    /// a.children`, `for b in index[a.k]`, `for b in f(a)`, `for b in xs[i + 1:]` traverse the
    /// outer element instead of joining with an independent collection.
    fn reads_elements(&self, lp: &NaturalLoop, inner: BlockId, var: VarId) -> bool {
        // A slice or a comprehension is a value without operands: the instructions inside its
        // span count as its operands.
        let values: Vec<(Span, VarId)> = lp
            .body
            .iter()
            .flat_map(|b| &self.f.block(*b).insts)
            .filter_map(|i| Some((i.span, i.kind.dst()?)))
            .collect();
        let mut seen = FxHashSet::default();
        let mut stack = vec![var];
        while let Some(v) = stack.pop() {
            if !seen.insert(v) {
                continue;
            }
            if let Some((bb, phi)) = self.phis.get(&v)
                && self.shape.in_body(lp, *bb)
            {
                stack.extend(phi.incoming.iter().map(|(_, x)| *x));
            } else if let Some((bb, inst)) = self.insts.get(&v)
                && self.shape.in_body(lp, *bb)
            {
                let element = matches!(inst.kind, InstKind::IterNext { .. })
                    && self
                        .f
                        .loops
                        .iter()
                        .any(|l| l.header == *bb && self.shape.in_body(l, inner));
                if element {
                    return true;
                }
                stack.extend(inst.kind.operands());
                stack.extend(
                    values
                        .iter()
                        .filter(|(s, _)| inst.span.start <= s.start && s.end <= inst.span.end)
                        .map(|(_, d)| *d),
                );
            }
        }
        false
    }

    /// Whether the comparison `cmp` selects the pairs a join keeps, in the inner loop `inner`:
    /// through `Copy` and `and` it decides a branch; it is never negated, never one alternative
    /// of an `or`, never picks a value for every pair (`x if a == b else y`, an `else` assigning
    /// what the `then` assigns), its true side never just continues the loop (`if a == b:
    /// continue` skips the self-pairs of an all-pairs loop), its false side does nothing of its
    /// own ([`Self::idle_on_mismatch`]), and it is no `elif` after an `if` handling other pairs
    /// ([`Self::after_other_work`]).
    fn selects_pairs(&self, cmp: VarId, inner: &NaturalLoop) -> bool {
        let alias = forward_aliases(self.f, &[cmp]);
        let negated = self.f.blocks.iter().flat_map(|b| &b.insts).any(|i| {
            matches!(&i.kind, InstKind::UnaryOp { op: UnaryOpKind::Not, operand, .. } if alias.contains(operand))
        });
        // An `or` merge: an operand branches into it when true.
        let alternative = self.f.blocks.iter().any(|m| {
            m.phis.iter().any(|p| {
                p.incoming.iter().any(|(_, v)| alias.contains(v))
                    && p.incoming.iter().any(|(from, v)| {
                        matches!(self.f.block(*from).terminator, Terminator::Branch { cond, then_bb, .. } if cond == *v && then_bb == m.id)
                    })
            })
        });
        let branches: Vec<(BlockId, BlockId, BlockId)> = self
            .f
            .blocks
            .iter()
            .filter_map(|b| match b.terminator {
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } if alias.contains(&cond) => Some((b.id, then_bb, else_bb)),
                _ => None,
            })
            .collect();
        // Both sides compute a value: they jump to one merge (not the loop header) whose phi
        // takes a value from the false side.
        let picks_value = branches.iter().any(|&(_, t, e)| {
            matches!((&self.f.block(t).terminator, &self.f.block(e).terminator),
                (Terminator::Jump(mt), Terminator::Jump(m)) if mt == m
                    && self.f.loops.iter().all(|lp| lp.header != *m)
                    && self.f.block(*m).phis.iter().any(|p| p.incoming.iter().any(|(from, _)| *from == e)))
        });
        !negated
            && !alternative
            && !picks_value
            && !branches.is_empty()
            && branches.iter().all(|&(from, then_bb, else_bb)| {
                !self.continues(from, then_bb)
                    && self.idle_on_mismatch(inner, then_bb, else_bb)
                    && !self.after_other_work(from)
            })
    }

    /// Whether a match of the comparison `cmp` leaves the inner loop `inner` (`break`,
    /// `return`, `raise`): only the first matching element of the inner collection is used.
    fn stops_at_first_match(&self, cmp: VarId, inner: &NaturalLoop) -> bool {
        let alias = forward_aliases(self.f, &[cmp]);
        let matches: Vec<BlockId> = self
            .f
            .blocks
            .iter()
            .filter_map(|b| match b.terminator {
                Terminator::Branch { cond, then_bb, .. } if alias.contains(&cond) => Some(then_bb),
                _ => None,
            })
            .collect();
        !matches.is_empty()
            && matches.iter().all(|&then_bb| {
                then_bb != inner.header
                    && !(self.shape.in_body(inner, then_bb)
                        && runs_again(self.shape, inner, then_bb))
            })
    }

    /// Whether block `from` runs only on the false side of another branch whose true side does
    /// work: an `elif` after an `if` that handles other pairs (`if a.x == b.k: ... elif a.y ==
    /// b.k: ...` matches on two keys, so one index skips pairs the other test handles).
    fn after_other_work(&self, from: BlockId) -> bool {
        let [p] = self.shape.preds(from) else {
            return false;
        };
        matches!(self.f.block(*p).terminator, Terminator::Branch { then_bb, else_bb, .. }
            if else_bb == from && then_bb != from && !self.continues(*p, then_bb))
    }

    /// Whether a pair whose keys differ does nothing of its own: the false edge `else_bb` of a
    /// branch on the comparison reaches, through blocks without instructions, either the next
    /// pair of the inner loop `inner` or a block of the loop the true edge `then_bb` reaches too
    /// (what every pair runs after the `if`; the merge of an `and` is one). An `else` with work,
    /// an `assert` raising on a mismatch, and statements after a `break` the match takes all
    /// need every pair: an index of the inner collection would skip them.
    fn idle_on_mismatch(&self, inner: &NaturalLoop, then_bb: BlockId, else_bb: BlockId) -> bool {
        // The blocks of the inner loop a matching pair runs, without going round the loop.
        let mut matched = FxHashSet::default();
        let mut stack = vec![then_bb];
        while let Some(b) = stack.pop() {
            if b != inner.header && self.shape.in_body(inner, b) && matched.insert(b) {
                stack.extend(self.f.block(b).terminator.successors());
            }
        }
        let mut seen = FxHashSet::default();
        let mut b = else_bb;
        loop {
            if b == inner.header || matched.contains(&b) {
                return true;
            }
            let block = self.f.block(b);
            if !self.shape.in_body(inner, b) || !seen.insert(b) || !block.insts.is_empty() {
                return false;
            }
            let Terminator::Jump(next) = block.terminator else {
                return false;
            };
            b = next;
        }
    }

    /// Whether block `to`, entered from block `from`, only continues a loop containing `from`.
    fn continues(&self, from: BlockId, to: BlockId) -> bool {
        let b = self.f.block(to);
        b.insts.is_empty()
            && b.phis.is_empty()
            && matches!(b.terminator, Terminator::Jump(h)
                if self.f.loops.iter().any(|lp| lp.header == h && self.shape.in_body(lp, from)))
    }

    /// The mapping the inner loop steps through by its keys, when the inner key is that key:
    /// `for k, v in d.items()` with the key `k`, or `for k in d.keys()` (`d`, from the
    /// iterable's text `inner_iter`).
    fn keyed_mapping(&self, inner: &ForLoop<'_>, key: VarId, source: &str) -> Option<Span> {
        let (element, _) = self.next_of(inner.lp)?;
        let inner_iter = slice(source, inner.iter_span);
        let (method, mapping) = [".items()", ".keys()"]
            .into_iter()
            .find_map(|m| Some((m, inner_iter.strip_suffix(m)?)))?;
        let mut key = key;
        while let Some(InstKind::Copy { src, .. }) = self.kind(key) {
            key = *src;
        }
        let first = |index: VarId| {
            matches!(
                self.kind(index),
                Some(InstKind::Const {
                    literal: ConstLiteral::Int(0),
                    ..
                })
            )
        };
        let is_key = match (method, self.kind(key)) {
            (".keys()", _) => self.whole_element(key),
            (_, Some(InstKind::SubscriptLoad { obj, index, .. })) => {
                *obj == element && first(*index)
            }
            _ => false,
        };
        is_key.then_some(Span {
            start: inner.iter_span.start,
            end: inner.iter_span.start + mapping.len() as u32,
        })
    }

    /// Whether `var` is a loop element itself (through `Copy`), not a part of it.
    fn whole_element(&self, var: VarId) -> bool {
        matches!(
            self.kind(self.shape.copy_root(var)),
            Some(InstKind::IterNext { .. })
        )
    }

    /// Whether the key `var` is known to be hashable: its inferred type, or every class of an
    /// inferred union, is a builtin whose instances hash by value (`str`, `int`, `float`,
    /// `bool`, `bytes`, `complex`, `frozenset`, `None`). A `tuple` hashes only when its items
    /// do, and a project class may set `__hash__ = None`.
    fn hashable(&self, var: VarId, types: &FxHashMap<VarId, Val>) -> bool {
        known_instance(types, var, HASHABLE)
    }

    /// The unhashable builtin type (`list`, `dict`, `set`, `bytearray`) the key `var` is known
    /// to have: its inferred type, or every class of an inferred union (the first one names
    /// it). A loop element over displays has the type of their elements.
    fn unhashable(&self, var: VarId, types: &FxHashMap<VarId, Val>) -> Option<&'static str> {
        const UNHASHABLE: &[&str] = &["list", "dict", "set", "bytearray"];
        let unhashable = |class: &str| {
            let name = class.strip_prefix("builtins.")?;
            UNHASHABLE.iter().find(|u| **u == name).copied()
        };
        match types.get(&var)? {
            Val::Inst(class, _) => unhashable(class),
            Val::Union(classes) => classes
                .iter()
                .map(|c| unhashable(c))
                .collect::<Option<Vec<_>>>()?
                .first()
                .copied(),
            Val::Ref(_) | Val::Class(_) | Val::Super(_) | Val::OneOf(_) | Val::Open(_) => None,
        }
    }

    /// Source form of a loop-element value: `order.customer_id`, `row["id"]`, `pair[0]`, `k`.
    fn element_text(&self, path: &Path, var: VarId) -> KeyText {
        let named = self.f.var_name(var).filter(|n| !n.starts_with('.'));
        let (_, inst) = self.insts[&var];
        match (named, &inst.kind) {
            (Some(n), _) => n.into(),
            (None, InstKind::AttrLoad { obj, attr, .. }) => {
                key_text![self.element_text(path, *obj), format!(".{attr}")]
            }
            // A constant subscript, not an unpacked component (whose index spans the target).
            (None, InstKind::SubscriptLoad { obj, index, .. })
                if self.insts[index].1.span != inst.span =>
            {
                let index = KeyText::excerpt(Place::new(path, self.insts[index].1.span));
                key_text![self.element_text(path, *obj), "[", index, "]"]
            }
            _ => KeyText::one_line(Place::new(path, inst.span)),
        }
    }
}

// ==================================================================================== OPT113

/// One data-sized `for` loop of a function.
struct ForLoop<'a> {
    lp: &'a NaturalLoop,
    /// Its index in the function's loops.
    index: usize,
    /// The iterable expression.
    iter_span: Span,
    iterable: VarId,
    /// The loop element and the values derived from it.
    element: FxHashSet<VarId>,
}

/// The comparison reported for one inner loop.
struct Join<'l, 'a> {
    span: Span,
    outer: &'l ForLoop<'a>,
    lhs: VarId,
    rhs: VarId,
    /// The side derived from the inner loop's element.
    inner_side: VarId,
    /// The comparison's result.
    cmp: VarId,
    /// `outer_key in inner_item`: the inner side is a container whose items are the keys.
    membership: bool,
}

/// `OPT113`: a nested-loop equi-join — `for a in A: for b in B: if a.k == b.k:` costs
/// O(n·m); indexing `B` by the key once costs O(n + m) (Advisory lane). One report per inner
/// loop, at its first matching comparison.
pub(crate) fn opt113(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    if !cx.enabled("OPT113", unit) {
        return;
    }
    let tcx = unit.type_ctx(cx);
    let no_types = FxHashMap::default();
    let constants = cx.fixed_constants(unit);
    let creators = Creators::new(cx, &tcx, &no_types, unit, &constants);
    // Asked only for a reported join.
    let origins = ItemOrigins::new(unit.input.ir);
    for f in &unit.input.ir.functions {
        if f.is_class_body || f.loops.len() < 2 {
            continue;
        }
        let sizes = Sizes::new(cx, &tcx, &no_types, FnShape::new(f), unit, &constants);
        let defs = Defs::new(&sizes.ix.shape);
        // Inferred only for a function with a report, and the premises' walks spend one budget.
        let mut types: Option<FxHashMap<VarId, Val>> = None;
        let mut budget: Option<Budget> = None;
        let unmade: Closure<VarId, bool> = Closure::new();
        // The explanations of the function's heuristic joins spend a budget of their own, so the
        // decisions of the other joins spend the shared one as they did.
        let mut explaining_budget: Option<Budget> = None;
        // Both loops are data-sized `for` loops (inlined comprehensions included).
        let fors: Vec<ForLoop<'_>> = f
            .loops
            .iter()
            .enumerate()
            .filter(|(_, lp)| sizes.data_sized(lp, &creators))
            .filter_map(|(i, lp)| defs.for_loop(i, lp))
            .collect();
        for inner in &fors {
            let mut hit: Option<Join<'_, '_>> = None;
            let outers = fors.iter().filter(|o| {
                o.lp.header != inner.lp.header
                    && defs.shape.in_body(o.lp, inner.lp.header)
                    && !defs.reads_elements(o.lp, inner.lp.header, inner.iterable)
            });
            for outer in outers {
                for inst in inner.lp.body.iter().flat_map(|b| &f.block(*b).insts) {
                    let InstKind::Compare { dst, op, lhs, rhs } = &inst.kind else {
                        continue;
                    };
                    let outer_inner = outer.element.contains(lhs) && inner.element.contains(rhs);
                    // A membership test against the inner item matches the outer key with one
                    // of its items.
                    let inner_side = match op {
                        CompareOpKind::Eq | CompareOpKind::In if outer_inner => *rhs,
                        CompareOpKind::Eq
                            if inner.element.contains(lhs) && outer.element.contains(rhs) =>
                        {
                            *lhs
                        }
                        _ => continue,
                    };
                    if hit.as_ref().is_none_or(|h| inst.span.start < h.span.start)
                        && defs.selects_pairs(*dst, inner.lp)
                    {
                        hit = Some(Join {
                            span: inst.span,
                            outer,
                            lhs: *lhs,
                            rhs: *rhs,
                            inner_side,
                            cmp: *dst,
                            membership: *op == CompareOpKind::In,
                        });
                    }
                }
            }
            if let Some(j) = hit {
                let path = unit.input.path.as_path();
                let lhs = defs.element_text(path, j.lhs);
                let rhs = defs.element_text(path, j.rhs);
                let (op, verb, target_op) = if j.membership {
                    (" in ", "tests", " in ")
                } else {
                    (" == ", "compares", "==")
                };
                let outer_side = if j.inner_side == j.lhs { j.rhs } else { j.lhs };
                let outer_iter = Text::from(cx.excerpt(path, j.outer.iter_span));
                let inner_iter = Text::from(cx.excerpt(path, inner.iter_span));
                let types = types.get_or_insert_with(|| tcx.infer(f));
                // In a `str` or `bytes`, `in` finds a substring (in `bytes`, also an integer), which
                // no index of the items an iteration gives finds.
                // A project `__contains__` decides membership by its own test (a range, a
                // pattern, a set described by a rule), which no index of the items an
                // iteration gives finds: heki cannot show that iterating the class yields what
                // its `__contains__` accepts.
                if j.membership
                    && (may_be_text(types, j.inner_side)
                        || runs_project_contains(types, cx.decls, j.inner_side))
                {
                    continue;
                }
                // A `set` or `dict` cannot hold an unhashable key. The keys of a membership test
                // are the outer key and the inner item's items, not the inner item.
                let keys: &[VarId] = if j.membership {
                    &[outer_side]
                } else {
                    &[j.inner_side, outer_side]
                };
                let unhashable = (keys.iter()).find_map(|&k| Some((k, defs.unhashable(k, types)?)));
                let premises = JoinPremises {
                    defs: &defs,
                    sizes: &sizes,
                    types,
                    decls: cx.decls,
                    kb: cx.kb,
                    asker: tcx.asker(),
                    origins: &origins,
                    budget: budget.get_or_insert_with(|| Budget::of_function("OPT113", f)),
                    unmade: &unmade,
                };
                // The step the decision stops at, when the run records open premises.
                let mut first: Option<JoinStep> = None;
                let JoinVerdict {
                    same_collection,
                    exact,
                } = premises.steps(inner, j.outer, &j, &mut |step| {
                    if cx.open_premises {
                        first = Some(step);
                    }
                    ControlFlow::Break(())
                });
                // The advice names a `set` or a `dict` only for keys known to be hashable, and
                // an index built before the outer loop only for an inner collection that is the
                // same on every outer iteration.
                let mut conditions: Vec<Text> = Vec::new();
                if !same_collection {
                    conditions.push(text![
                        "`",
                        inner_iter.clone(),
                        "` is the same collection, with the same keys, on every iteration of the outer loop"
                    ]);
                }
                // The index holds the inner keys (for a membership test, keys equal to the outer
                // key: the outer key's type tells).
                let key = if j.membership {
                    outer_side
                } else {
                    j.inner_side
                };
                if unhashable.is_none() && !defs.hashable(key, types) {
                    conditions.push("the keys are hashable".into());
                }
                // The index of a membership test holds the inner item's items: it finds what `in`
                // finds when `in` compares the items by equality, as in a builtin collection, and
                // holds them only when they hash, as the items of a `set` and the keys of a `dict`
                // do.
                if j.membership {
                    if !known_instance(types, j.inner_side, ITEM_COLLECTIONS) {
                        conditions.push(text![
                            "each element of `",
                            inner_iter.clone(),
                            "` is a `list`, `tuple`, `set`, `frozenset` or `dict`"
                        ]);
                    }
                    if !known_instance(types, j.inner_side, HASHED_COLLECTIONS) {
                        conditions.push(text![
                            "the items of each element of `",
                            inner_iter.clone(),
                            "` are hashable"
                        ]);
                    }
                }
                let advice = if let Some((k, kind)) = unhashable {
                    text![
                        "`",
                        defs.element_text(path, k),
                        format!("` is an unhashable `{kind}`, so index `"),
                        inner_iter.clone(),
                        "` by a hashable form of it (a `tuple` or `frozenset` of its items) before the outer loop"
                    ]
                } else if j.membership {
                    let item = if defs.stops_at_first_match(j.cmp, inner.lp) {
                        "the first element holding it"
                    } else {
                        "the list of elements holding it"
                    };
                    text![
                        "index the items of each element of `",
                        inner_iter.clone(),
                        format!(
                            "` in a `dict` from each item to {item} before the outer loop, then look each outer key up in it"
                        )
                    ]
                } else if !defs.stops_at_first_match(j.cmp, inner.lp) {
                    // Every match is used: an index must keep each key's elements, duplicates
                    // included, and an outer key that matches nothing still gets its empty
                    // list (a lookup with a default, not a loop over the index).
                    let empty_groups = "then read each outer key with `.get(key, [])` so that a key with no element keeps its empty list";
                    if defs.whole_element(j.inner_side) {
                        text![
                            "group the elements of `",
                            inner_iter.clone(),
                            format!(
                                "` by value in a `dict` (value → list of equal elements) before the outer loop, {empty_groups}"
                            )
                        ]
                    } else {
                        text![
                            "index `",
                            inner_iter.clone(),
                            "` in a `dict` from `",
                            defs.element_text(path, j.inner_side),
                            format!(
                                "` to the list of elements with that key before the outer loop, {empty_groups}"
                            )
                        ]
                    }
                } else if defs.whole_element(j.inner_side) {
                    text![
                        "build a `set` of `",
                        inner_iter.clone(),
                        "` before the outer loop"
                    ]
                } else {
                    text![
                        "index `",
                        inner_iter.clone(),
                        "` by `",
                        defs.element_text(path, j.inner_side),
                        "` in a `dict` before the outer loop"
                    ]
                };
                let help = if let Some(mapping) = (!j.membership)
                    .then(|| defs.keyed_mapping(inner, j.inner_side, unit.analyzed_source()))
                    .flatten()
                {
                    // Its keys are hashable, and a lookup reads the mapping as it is then.
                    let mapping = cx.excerpt(path, mapping);
                    text![
                        "`",
                        mapping.clone(),
                        "` is already keyed by `",
                        defs.element_text(path, j.inner_side),
                        "`: look each outer key up in it (`",
                        mapping,
                        ".get(...)`) instead of looping over it"
                    ]
                } else if conditions.is_empty() {
                    advice
                } else {
                    let mut help = Text::from("if ");
                    for (i, condition) in conditions.into_iter().enumerate() {
                        if i > 0 {
                            help.push_str(" and ");
                        }
                        help.append(condition);
                    }
                    text![help, ", ", advice]
                };
                // An exact report states its claim: what a pair that does not match runs.
                let message = if exact {
                    text![
                        "each time the loop over `",
                        inner_iter.clone(),
                        "` runs inside the loop over `",
                        outer_iter,
                        format!("`, it {verb} `"),
                        lhs.clone(),
                        op,
                        rhs.clone(),
                        "` and does nothing else for an item that does not match"
                    ]
                } else {
                    text![
                        "nested loops join `",
                        outer_iter,
                        "` and `",
                        inner_iter.clone(),
                        "` on `",
                        lhs.clone(),
                        op,
                        rhs.clone(),
                        "`"
                    ]
                };
                let d = cx
                    .emit(
                        out,
                        "OPT113",
                        unit,
                        j.span,
                        heki_effect::func_qualname(f),
                        key_text![lhs, target_op, rhs],
                        message,
                        None,
                        &[],
                    )
                    .expect("the rule runs on the unit: it returned at its start otherwise");
                d.help = Some(help);
                d.certainty = premises::tier("OPT113", exact).at_most(d.certainty);
                if cx.open_premises && !exact {
                    let explaining = JoinPremises {
                        budget: explaining_budget
                            .get_or_insert_with(|| Budget::of_function("OPT113", f)),
                        ..premises
                    };
                    let mut open: Vec<OpenRecord> = Vec::new();
                    let path = &unit.input.path;
                    let mut record = |step: JoinStep| match step {
                        JoinStep::Open(cause, at) => {
                            let told = open.iter().any(|o| {
                                matches!(o, OpenRecord::Premise(p)
                                    if p.premise == cause.premise.name && p.cause == cause.id)
                            });
                            if !told {
                                let at = at
                                    .map(|(span, what)| cx.related_at(path, span, what.to_owned()));
                                open.push(cause.open_at(at, None).into());
                            }
                        }
                        JoinStep::TripsFixed(span, which) => {
                            let at = cx.related_at(path, span, which.to_owned());
                            let condition = premises::TRIP_COUNT_FIXED.open_at(Some(at), None);
                            if !open.contains(&condition) {
                                open.push(condition);
                            }
                        }
                    };
                    first.into_iter().for_each(&mut record);
                    explaining.steps(inner, j.outer, &j, &mut |step| {
                        record(step);
                        ControlFlow::Continue(())
                    });
                    d.open_records = open;
                }
                if exact {
                    d.evidence = Some(text![
                        "established: both loops step through inputs, a pair that does not match runs only the comparison, and `",
                        inner_iter,
                        "` is the same collection, with the same keys, on every outer iteration"
                    ]);
                }
            }
        }
    }
}

/// Builtin collections whose `in` compares the key with their items by equality (with the keys
/// of a `dict`), as an index of those items does.
const ITEM_COLLECTIONS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "builtins.dict",
];

/// Builtin collections whose items (a `dict`'s keys) all hash.
const HASHED_COLLECTIONS: &[&str] = &["builtins.set", "builtins.frozenset", "builtins.dict"];

/// Whether `v` may be a `str`, `bytes` or `bytearray` by its inferred type, for which `in` tests
/// a substring.
fn may_be_text(types: &FxHashMap<VarId, Val>, v: VarId) -> bool {
    const TEXT: &[&str] = &["builtins.str", "builtins.bytes", "builtins.bytearray"];
    match types.get(&v) {
        Some(Val::Inst(class, _)) => TEXT.contains(&class.as_str()),
        Some(Val::Union(members)) => members.iter().any(|c| TEXT.contains(&c.as_str())),
        _ => false,
    }
}

/// Whether `x in v` may run a project `__contains__`: the class of `v` by its inferred type (a
/// member of a union) finds one along its MRO.
fn runs_project_contains(
    types: &FxHashMap<VarId, Val>,
    decls: &heki_effect::ProjectDecls,
    v: VarId,
) -> bool {
    let project = |class: &str| decls.mro_method(class, "__contains__").is_some();
    match types.get(&v) {
        Some(Val::Inst(class, _)) => project(class),
        Some(Val::Union(members)) => members.iter().any(|c| project(c)),
        _ => false,
    }
}

/// Builtins whose instances hash by value.
const HASHABLE: &[&str] = &[
    "builtins.str",
    "builtins.int",
    "builtins.float",
    "builtins.bool",
    "builtins.bytes",
    "builtins.complex",
    "builtins.frozenset",
    "builtins.NoneType",
];

/// Collection methods that only read their receiver.
const READING_METHODS: &[&str] = &[
    "items",
    "keys",
    "values",
    "get",
    "index",
    "count",
    "copy",
    "split",
    "rsplit",
    "splitlines",
    "strip",
    "lower",
    "upper",
    "startswith",
    "endswith",
];

/// Whether `v` is known to be an instance of one of `classes`: its inferred type, or every class
/// of an inferred union.
fn known_instance(types: &FxHashMap<VarId, Val>, v: VarId, classes: &[&str]) -> bool {
    known_classes(types, v, classes).is_some()
}

/// The classes `v` is known to be an instance of, each one of `classes`: its inferred type, or
/// every class of an inferred union.
fn known_classes<'t>(
    types: &'t FxHashMap<VarId, Val>,
    v: VarId,
    classes: &[&str],
) -> Option<Vec<&'t str>> {
    let own: Vec<&str> = match types.get(&v) {
        Some(Val::Inst(class, _)) => vec![class.as_str()],
        Some(Val::Union(members)) => members.iter().map(String::as_str).collect(),
        _ => return None,
    };
    own.iter().all(|c| classes.contains(c)).then_some(own)
}

/// Methods whose result steps through their receiver's items or text without running code of
/// the project, and the receivers they do it for: the views of a `dict`, the pieces of a `str`.
const VIEWS: &[(&str, &[&str])] = &[
    ("items", &["builtins.dict"]),
    ("keys", &["builtins.dict"]),
    ("values", &["builtins.dict"]),
    ("split", &["builtins.str", "builtins.bytes"]),
    ("rsplit", &["builtins.str", "builtins.bytes"]),
    ("splitlines", &["builtins.str", "builtins.bytes"]),
];

/// The method stepping through a value calls.
const ITERATES: &[&str] = &["__iter__"];

/// The builtin containers whose iteration runs no code of the project.
const CONTAINERS: &[&str] = &[
    "builtins.list",
    "builtins.tuple",
    "builtins.set",
    "builtins.frozenset",
    "builtins.dict",
    "builtins.str",
    "builtins.bytes",
    "builtins.range",
];

/// One step of an `OPT113` report's exact tier that does not hold ([`JoinPremises::steps`]).
enum JoinStep {
    /// A premise of the claim is open, at the span named (`None`: at the comparison).
    Open(&'static OpenCause, Option<(Span, &'static str)>),
    /// The code fixes or caps the trip count of the loop at the span named: the claim holds,
    /// but the exact tier leaves the report out ("Trip count open", a condition that is no
    /// premise).
    TripsFixed(Span, &'static str),
}

/// The decision on one `OPT113` report's exact tier ([`JoinPremises::steps`]).
struct JoinVerdict {
    /// The inner loop steps through the same collection, with the same keys, on every outer
    /// iteration: what the help's advice needs, whatever the tier.
    same_collection: bool,
    exact: bool,
}

/// What an instruction on the path of a pair whose keys differ does
/// ([`JoinPremises::idle_on_mismatch`]).
enum PairWork {
    /// The loads of the two keys, or the comparison, running no code of the project.
    Idle,
    /// A load of a key that may run code of the project ("Equality of keys"), and why.
    KeyLoad(&'static OpenCause),
    /// Anything else ("Idle on a mismatch").
    Other,
}

/// The premises of an `OPT113` report's exact tier besides the comparison of keys,
/// each established or not; a walk that runs out of its budget establishes nothing.
struct JoinPremises<'p, 'a, 'c> {
    defs: &'p Defs<'p>,
    sizes: &'p Sizes<'a, 'c>,
    /// The function's inferred types, annotations included (assumption R2).
    types: &'p FxHashMap<VarId, Val>,
    decls: &'p ProjectDecls,
    kb: &'p EffectiveEcosystemKb,
    /// The code of the function: a value of a production module is no instance of a subclass in
    /// a test module (R2).
    asker: Asker,
    origins: &'p ItemOrigins<'a>,
    budget: &'p Budget,
    /// Whether a value reaches, through phis, one the function does not make itself as a
    /// builtin container ([`Self::made_here`]), decided once for all the joins of the function.
    unmade: &'p Closure<VarId, bool>,
}

impl JoinPremises<'_, '_, '_> {
    /// The decision on the exact tier of the join of `inner`'s items with `outer`'s at the
    /// comparison `cmp` (`key`: its inner side), each step that does not hold told to `steps`,
    /// in the order the decision takes them: the same collection, the same keys, both loops
    /// through inputs, both trip counts open, idle on a mismatch with keys loaded without code,
    /// and the inner loop advanced without code. A decision stops at the first, so it spends no
    /// budget on the steps after it; an explanation goes on.
    fn steps(
        &self,
        inner: &ForLoop<'_>,
        outer: &ForLoop<'_>,
        join: &Join<'_, '_>,
        steps: &mut dyn FnMut(JoinStep) -> ControlFlow<()>,
    ) -> JoinVerdict {
        let key = join.inner_side;
        let mut told = Told::new(steps);
        let collection = self.same_collection_each_time(inner, outer);
        if !collection && told.step(JoinStep::Open(&premises::COLLECTION_MAY_CHANGE, None)) {
            return JoinVerdict {
                same_collection: false,
                exact: false,
            };
        }
        let keys = self.keys_unchanged(outer, key);
        if !keys && told.step(JoinStep::Open(&premises::KEYS_MAY_CHANGE, None)) {
            return JoinVerdict {
                same_collection: false,
                exact: false,
            };
        }
        let same_collection = collection && keys;
        let verdict = |told: &Told<'_, JoinStep>| JoinVerdict {
            same_collection,
            exact: !told.open,
        };
        for (lp, which) in [(outer, "the outer loop"), (inner, "the inner loop")] {
            if let Err(cause) = self.steps_through_inputs(lp)
                && told.step(JoinStep::Open(cause, Some((lp.iter_span, which))))
            {
                return verdict(&told);
            }
        }
        for (lp, which) in [(outer, "the outer loop"), (inner, "the inner loop")] {
            if !self.trips_open(lp) && told.step(JoinStep::TripsFixed(lp.iter_span, which)) {
                return verdict(&told);
            }
        }
        if !self.idle_on_mismatch(inner, outer, join, &mut told) && told.stopped {
            return verdict(&told);
        }
        if let Err(cause) = self.steps_run_no_code(inner) {
            let at = Some((inner.iter_span, "the inner loop's iterable"));
            told.step(JoinStep::Open(cause, at));
        }
        verdict(&told)
    }

    fn builtin_type(&self, v: VarId, classes: &[&str]) -> bool {
        known_instance(self.types, v, classes)
    }

    /// Whether loading `attr` from `obj` reads a plain attribute of a project class heki knows
    /// `obj` to be an instance of (every class of a union), running no code of the project
    /// (`ProjectDecls::plain_attr`). An object of unknown class may have a property of that
    /// name.
    fn plain_key_attr(&self, obj: VarId, attr: &str) -> bool {
        match self.types.get(&obj) {
            Some(Val::Inst(class, _)) => self.decls.plain_attr(class, attr),
            Some(Val::Union(classes)) => classes.iter().all(|c| self.decls.plain_attr(c, attr)),
            _ => false,
        }
    }

    /// Whether the inner loop's builtin step makes tuples: it steps through `items()` of a
    /// `dict`, `enumerate(...)`, or `zip(...)`.
    fn steps_through_tuples(&self, inner: &ForLoop<'_>) -> bool {
        let shape = &self.sizes.ix.shape;
        match shape.inst(shape.copy_root(inner.iterable)).map(|i| &i.kind) {
            Some(InstKind::MethodCall { recv, method, .. }) => {
                method == "items" && self.builtin_type(*recv, &["builtins.dict"])
            }
            Some(InstKind::Call {
                callee_var, callee, ..
            }) => matches!(
                self.sizes.ix.builtin(*callee_var, callee),
                Some("enumerate" | "zip")
            ),
            _ => false,
        }
    }

    /// Whether no project class derived from one of `classes` whose instances the function may
    /// hold overrides `method`, looked up `by_name` or called implicitly
    /// ([`ProjectDecls::method_not_overridden_for`]).
    fn not_overridden(&self, classes: &[&str], method: &str, by_name: bool) -> bool {
        classes.iter().all(|class| {
            (self.decls).method_not_overridden_for(class, method, by_name, self.kb, self.asker)
        })
    }

    /// Whether an operation on `v` that calls `methods` of its class runs no code of the project:
    /// its type is one of `classes`, and no project subclass of that type defines its own one of
    /// `methods`, looked up `by_name` or called implicitly.
    /// A container the function makes itself is of the builtin's own class.
    fn runs_as_builtin(&self, v: VarId, classes: &[&str], methods: &[&str], by_name: bool) -> bool {
        known_classes(self.types, v, classes).is_some_and(|own| {
            self.made_here(v) || (methods.iter()).all(|m| self.not_overridden(&own, m, by_name))
        })
    }

    /// Whether the function makes `v` itself as a builtin container: a display, a
    /// comprehension's result, or what a builtin that builds one returns (`sorted`, `list`,
    /// `range`, ...), also through a phi of such values (`[] if xs is None else list(xs)`).
    fn made_here(&self, v: VarId) -> bool {
        const BUILDS: &[&str] = &[
            "sorted",
            "list",
            "tuple",
            "set",
            "frozenset",
            "dict",
            "range",
        ];
        let (ix, shape, f) = (&self.sizes.ix, &self.sizes.ix.shape, self.defs.f);
        let kind = |v: VarId| shape.inst(v).map(|i| &i.kind);
        let made = |v: VarId| match kind(v) {
            Some(InstKind::AllocBuiltin { .. } | InstKind::DictLiteral { .. }) => true,
            Some(InstKind::Call {
                callee_var, callee, ..
            }) => {
                // `list[str]()` makes a `list` as `list()` does.
                let builtin = match callee_var.and_then(kind) {
                    Some(InstKind::SubscriptLoad { obj, .. }) => {
                        BUILDS.iter().find_map(|b| ix.builtin(Some(*obj), b))
                    }
                    _ => ix.builtin(*callee_var, callee),
                };
                builtin.is_some_and(|b| BUILDS.contains(&b))
            }
            _ => false,
        };
        let unmade = self.unmade.ask(
            self.budget,
            shape.copy_root(v),
            |v| !matches!(shape.def(v), Def::Phi(..)) && !made(v),
            |v, out| {
                if let Def::Phi(b, i) = shape.def(v) {
                    let incoming = f.block(b).phis[i as usize].incoming.iter();
                    out.extend(incoming.map(|(_, x)| shape.copy_root(*x)));
                }
            },
        );
        // A walk past its budget establishes nothing.
        matches!(unmade.as_ref(), Answer::Known(unmade) if !**unmade)
    }

    /// Whether running `inst` may run code of the project that reaches a value `hit` accepts: a
    /// call (but an inert builtin, or a method of a builtin container that no project subclass of
    /// it defines, which only stores or reads its arguments) that receives one or a closure
    /// capturing one, a call of such a closure, a method of one that is not a reading one, an
    /// in-place operator on one, the making of a closure that captures one, or a `yield` or
    /// `await`, after which other code may run.
    fn runs_code_reaching(&self, inst: &Inst, hit: &dyn Fn(VarId) -> bool) -> bool {
        let shape = &self.sizes.ix.shape;
        let captures = |v: VarId| {
            matches!(
                shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::MakeClosure { captured, .. }) if captured.iter().any(|c| hit(*c))
            )
        };
        let handed = |args: &[VarId], kwargs: &[(Option<String>, VarId)]| {
            args.iter()
                .chain(kwargs.iter().map(|(_, v)| v))
                .any(|a| hit(*a) || captures(*a))
        };
        match &inst.kind {
            InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => {
                callee_var.is_some_and(captures)
                    || (!self.inert_builtin(*callee_var, callee, args, kwargs)
                        && handed(args, kwargs))
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } => {
                (hit(*recv) && !READING_METHODS.contains(&method.as_str()))
                    || (!self.runs_as_builtin(*recv, CONTAINERS, &[method.as_str()], true)
                        && handed(args, kwargs))
            }
            InstKind::MakeClosure { captured, .. } => captured.iter().any(|c| hit(*c)),
            // `rows += [...]` extends a list in place.
            InstKind::BinOp {
                lhs,
                in_place: true,
                ..
            } => hit(*lhs),
            InstKind::Yield { .. } | InstKind::YieldFrom { .. } | InstKind::Await { .. } => true,
            _ => false,
        }
    }

    /// Whether a call is to a builtin that changes no argument and runs no code of the project: no function handed to it (a `key=`, any keyword, `map` / `filter`'s function,
    /// a `lambda` or a generator expression as an argument).
    fn inert_builtin(
        &self,
        callee_var: Option<VarId>,
        callee: &str,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
    ) -> bool {
        let shape = &self.sizes.ix.shape;
        let builtin = self.sizes.ix.builtin(callee_var, callee);
        builtin.is_some_and(|name| name != "map" && name != "filter")
            && kwargs.is_empty()
            && !args.iter().any(|a| {
                matches!(
                    shape.inst(*a).map(|i| &i.kind),
                    Some(InstKind::MakeClosure { .. } | InstKind::MakeGenExpr { .. })
                )
            })
    }

    /// The loop steps through items of the function's inputs: every source of its items is a
    /// parameter, an attribute or an item of one (a call result needs the catalog to say what
    /// it yields, and a method's receiver, a module constant, or a display is not an input).
    /// Otherwise why not, from the first source that is not an input.
    fn steps_through_inputs(&self, lp: &ForLoop<'_>) -> Result<(), &'static OpenCause> {
        // Open (a budget spent) establishes nothing.
        let origins = self
            .origins
            .of_loop(self.budget, self.defs.f.id, lp.index)
            .open_means(BTreeSet::new());
        let not_an_input = origins
            .iter()
            .map(|o| o.source)
            .find(|s| !matches!(s, ItemSource::Param(_) | ItemSource::ParamPart(_)));
        match not_an_input {
            Some(ItemSource::Fixed) => Err(&premises::INPUT_ITEMS_FIXED_BY_THE_CODE),
            Some(_) => Err(&premises::ITEMS_NOT_FROM_THE_INPUTS),
            // A loop whose items heki follows to no source steps through no input either.
            None => (!origins.is_empty())
                .then_some(())
                .ok_or(&premises::ITEMS_NOT_FROM_THE_INPUTS),
        }
    }

    /// The code fixes no trip count of the loop: a fixed count past 16 is no evidence either
    /// way, so the exact tier leaves it out (a smaller one is not reported at all).
    fn trips_open(&self, lp: &ForLoop<'_>) -> bool {
        self.sizes
            .ix
            .fixed_trips(lp.lp, &mut |inst| self.sizes.capped_len(inst))
            .is_open()
    }

    /// A pair whose keys differ runs nothing but the comparison: from the inner loop's header,
    /// every block a pair runs until the next pair, taking the false side of the comparison's
    /// branch, holds only the loads of the two items' keys and the comparison, and no other
    /// branch (an earlier `and` operand, an `if` around the test), `return`, `raise`, or way
    /// out of the inner loop. Each block that does not is told to `told`: a key load that may
    /// run code leaves "Equality of keys" open, any other work "Idle on a mismatch".
    fn idle_on_mismatch(
        &self,
        inner: &ForLoop<'_>,
        outer: &ForLoop<'_>,
        join: &Join<'_, '_>,
        told: &mut Told<'_, JoinStep>,
    ) -> bool {
        let cmp = join.cmp;
        let f = self.defs.f;
        let shape = &self.sizes.ix.shape;
        let alias = forward_aliases(f, &[cmp]);
        let header = inner.lp.header;
        let key = |v: &VarId| inner.element.contains(v) || outer.element.contains(v);
        // A constant read only as the index of a key (`row["id"]`) runs no code either.
        let index_of_key = |c: &VarId| {
            shape.readers(*c).iter().all(|u| {
                matches!(*u, Use::Inst(b, i) if matches!(
                    &f.block(b).insts[i as usize].kind,
                    InstKind::SubscriptLoad { dst, index, .. } if index == c && key(dst)
                ))
            })
        };
        // A key load runs no code of the project: a plain attribute of an item whose class heki
        // knows, an item of a builtin container whose method that reads it no project subclass
        // defines, or a component of the tuple the inner loop's builtin step makes (`for k, v in
        // d.items()`).
        let tuple_item = self
            .steps_through_tuples(inner)
            .then(|| self.defs.next_of(inner.lp).map(|(e, _)| e))
            .flatten();
        let work = |inst: &Inst| match &inst.kind {
            InstKind::IterNext { .. } => PairWork::Idle,
            InstKind::Const { dst, .. } if index_of_key(dst) => PairWork::Idle,
            InstKind::Copy { dst, .. } if key(dst) => PairWork::Idle,
            InstKind::AttrLoad { dst, obj, attr } if key(dst) => {
                if self.plain_key_attr(*obj, attr) {
                    PairWork::Idle
                } else {
                    PairWork::KeyLoad(self.key_load_cause(*obj))
                }
            }
            InstKind::SubscriptLoad {
                dst, obj, index, ..
            } if key(dst) => {
                // An unpacking iterates the item, a subscript reads it through `__getitem__`,
                // which runs a `dict` subclass's `__missing__` for a missing key.
                let methods: &[&str] = if is_unpacking(shape, *index, inst.span) {
                    ITERATES
                } else {
                    &["__getitem__", "__missing__"]
                };
                if tuple_item == Some(shape.copy_root(*obj))
                    || self.runs_as_builtin(*obj, CONTAINERS, methods, false)
                {
                    PairWork::Idle
                } else {
                    PairWork::KeyLoad(self.key_load_cause(*obj))
                }
            }
            // A membership test runs the inner item's `__contains__`: a builtin container's
            // runs no code of the project, unless a project subclass of it defines its own.
            InstKind::Compare { dst, .. } if *dst == cmp => {
                if !join.membership
                    || self.runs_as_builtin(join.inner_side, CONTAINERS, &["__contains__"], false)
                {
                    PairWork::Idle
                } else {
                    PairWork::KeyLoad(self.key_load_cause(join.inner_side))
                }
            }
            _ => PairWork::Other,
        };
        let mut idle = true;
        let found = walk::reach(
            self.budget,
            [header],
            |b, out| {
                match f.block(b).terminator {
                    Terminator::Branch { cond, else_bb, .. } if alias.contains(&cond) => {
                        out.push(else_bb);
                    }
                    ref t => out.extend(t.successors()),
                }
                // The next pair starts at the header again; its exit ends the loop.
                out.retain(|s| *s != header && (b != header || shape.in_loop(inner.index, *s)));
            },
            |b| {
                let block = f.block(b);
                let other_branch = b != header
                    && matches!(block.terminator, Terminator::Branch { cond, .. } if !alias.contains(&cond));
                let leaves = matches!(
                    block.terminator,
                    Terminator::Return(_) | Terminator::Raise(_) | Terminator::Unreachable
                );
                let inside = shape.in_loop(inner.index, b);
                let mut other = !inside || other_branch || leaves;
                let mut key_load = None;
                for inst in &block.insts {
                    match work(inst) {
                        PairWork::Idle => {}
                        PairWork::KeyLoad(cause) => {
                            key_load.get_or_insert((cause, inst.span));
                        }
                        PairWork::Other => other = true,
                    }
                }
                idle &= key_load.is_none() && !other;
                let mut stop = false;
                if let Some((cause, span)) = key_load {
                    stop = told.step(JoinStep::Open(cause, Some((span, "the key load"))));
                }
                if other && !stop {
                    stop = told.step(JoinStep::Open(&premises::WORK_ON_A_MISMATCH, None));
                }
                // An explanation goes on through the inner loop only.
                if stop {
                    walk::Visit::Stop(())
                } else if inside {
                    walk::Visit::Expand
                } else {
                    walk::Visit::Prune
                }
            },
        );
        // A walk past its budget establishes nothing.
        let _ = found.is_open() && told.step(JoinStep::Open(&premises::WORK_ON_A_MISMATCH, None));
        idle && matches!(found, Answer::Known(None))
    }

    /// Why a key the inner loop loads from `obj` may run code of the project: the type of `obj`
    /// is unknown, or it is known and the load is not a plain one of it.
    fn key_load_cause(&self, obj: VarId) -> &'static OpenCause {
        match self.types.get(&obj) {
            Some(Val::Inst(_, _) | Val::Union(_)) => &premises::KEY_LOAD_MAY_RUN_CODE,
            _ => &premises::ITEM_TYPE_UNKNOWN,
        }
    }

    /// Advancing the inner loop runs no code of the project: its iterable is a builtin
    /// container by its type (an annotation counts, assumption R2), a display or a
    /// comprehension's result, a builtin that builds a container (`sorted`, `list`, `range`,
    /// ...), a view of a `dict` or the pieces of a `str`, or `enumerate` / `zip` / `reversed` /
    /// `iter` of such iterables, also through a phi. A value of unknown type (it may be a
    /// generator), a `map` or `filter` call, or any other call may run code for every pair:
    /// why, from the first value that may.
    fn steps_run_no_code(&self, inner: &ForLoop<'_>) -> Result<(), &'static OpenCause> {
        let f = self.defs.f;
        let shape = &self.sizes.ix.shape;
        let ix = &self.sizes.ix;
        // The arguments of a lazy builtin, which steps through them, and the methods of theirs
        // it calls to do so: `reversed` calls `__reversed__`, or `__len__` and `__getitem__` of
        // a sequence without one, the others `__iter__`.
        fn lazy<'i>(
            ix: &FnIndex<'_>,
            shape: &FnShape<'_>,
            inst: &'i Inst,
        ) -> Option<(&'i [VarId], &'static [&'static str])> {
            match &inst.kind {
                InstKind::Call {
                    dst,
                    callee_var,
                    callee,
                    args,
                    ..
                } => {
                    let methods = match ix.builtin(*callee_var, callee)? {
                        "enumerate" | "zip" | "iter" => ITERATES,
                        "reversed" => &["__reversed__", "__len__", "__getitem__"],
                        _ => return None,
                    };
                    (0..args.len())
                        .all(|i| !shape.is_starred(*dst, i))
                        .then_some((args.as_slice(), methods))
                }
                _ => None,
            }
        }
        // A value and the methods of it that stepping through it calls.
        let found = walk::reach(
            self.budget,
            [(inner.iterable, ITERATES)],
            |(v, methods), out| {
                let v = shape.copy_root(v);
                if let Def::Phi(b, i) = shape.def(v) {
                    let incoming = f.block(b).phis[i as usize].incoming.iter();
                    out.extend(incoming.map(|(_, x)| (*x, methods)));
                } else {
                    // The visit expands no other value than a lazy builtin.
                    let lazy = shape.inst(v).and_then(|i| lazy(ix, shape, i));
                    out.extend(
                        lazy.into_iter()
                            .flat_map(|(args, methods)| args.iter().map(move |a| (*a, methods))),
                    );
                }
            },
            |(v, methods)| {
                let v = shape.copy_root(v);
                let inst = shape.inst(v);
                // A phi through its inputs, a lazy builtin through its arguments.
                if matches!(shape.def(v), Def::Phi(..))
                    || inst.is_some_and(|i| lazy(ix, shape, i).is_some())
                {
                    return walk::Visit::Expand;
                }
                // Whether the value builds a container, and whether its type decides that.
                let (builds, by_type) = match inst.map(|i| &i.kind) {
                    _ if self.made_here(v) => (true, false),
                    Some(InstKind::Call { .. }) => (false, false),
                    Some(InstKind::MethodCall { recv, method, .. }) => (
                        VIEWS.iter().any(|(m, classes)| {
                            m == method && self.runs_as_builtin(*recv, classes, &[*m], true)
                        }),
                        false,
                    ),
                    _ => (self.runs_as_builtin(v, CONTAINERS, methods, false), true),
                };
                // A type annotation closes an unknown type, unless a project subclass of a
                // builtin container defines its own one of those methods.
                let unknown_type = by_type
                    && !matches!(self.types.get(&v), Some(Val::Inst(_, _) | Val::Union(_)))
                    && methods
                        .iter()
                        .all(|m| self.not_overridden(CONTAINERS, m, false));
                if builds {
                    walk::Visit::Prune
                } else if unknown_type {
                    walk::Visit::Stop(&premises::ITERABLE_TYPE_UNKNOWN)
                } else {
                    walk::Visit::Stop(&premises::ADVANCING_RUNS_CODE)
                }
            },
        );
        // A walk past its budget establishes nothing.
        found
            .open_means(Some(&premises::ADVANCING_RUNS_CODE))
            .map_or(Ok(()), Err)
    }

    /// The outer loop leaves the compared key of every inner item as it is: it stores into or
    /// deletes no attribute or constant item that the key `key` loads from the inner item
    /// (`b.k = ...` for the key `b.k`), and changes neither the key's object nor an object the key
    /// is loaded from with a method that is not a reading one.
    fn keys_unchanged(&self, outer: &ForLoop<'_>, key: VarId) -> bool {
        let f = self.defs.f;
        let shape = &self.sizes.ix.shape;
        let in_outer = |b: BlockId| shape.in_loop(outer.index, b);
        // Each load on the way from the inner item to the key: the object it reads (through
        // copies), and the attribute or constant item it takes (`None`: a computed item).
        let mut loads: Vec<(VarId, Option<&str>)> = Vec::new();
        let walked = walk::reach(
            self.budget,
            [key],
            |v, out| {
                if let Some(InstKind::AttrLoad { obj, .. } | InstKind::SubscriptLoad { obj, .. }) =
                    shape.inst(shape.copy_root(v)).map(|i| &i.kind)
                {
                    out.push(*obj);
                }
            },
            |v| {
                match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
                    Some(InstKind::AttrLoad { obj, attr, .. }) => {
                        loads.push((shape.copy_root(*obj), Some(attr.as_str())));
                    }
                    Some(InstKind::SubscriptLoad { obj, key_const, .. }) => {
                        loads.push((shape.copy_root(*obj), key_const.as_deref()));
                    }
                    _ => {}
                }
                walk::Visit::<()>::Expand
            },
        );
        let key = shape.copy_root(key);
        // A store, a deletion, or a changing method of the key's object or of an object the key
        // is loaded from, at what the key loads (`None`: anything).
        let on_the_way = |v: VarId| {
            let v = shape.copy_root(v);
            v == key || loads.iter().any(|(read, _)| *read == v)
        };
        let rekeys = |inst: &Inst| {
            if self.runs_code_reaching(inst, &on_the_way) {
                return true;
            }
            let (obj, what) = match &inst.kind {
                InstKind::AttrStore { obj, attr, .. } | InstKind::AttrDelete { obj, attr } => {
                    (*obj, Some(attr.as_str()))
                }
                InstKind::SubscriptStore { obj, index, .. }
                | InstKind::SubscriptDelete { obj, index, .. } => (*obj, shape.str_const(*index)),
                _ => return false,
            };
            let obj = shape.copy_root(obj);
            obj == key
                || loads.iter().any(|(read, step)| {
                    *read == obj && (what.is_none() || step.is_none() || what == *step)
                })
        };
        !walked.is_open()
            && !f
                .blocks
                .iter()
                .filter(|b| in_outer(b.id))
                .any(|b| b.insts.iter().any(rekeys))
    }

    /// The inner loop steps through the same collection on every iteration of the outer one:
    /// its iterable is bound before the outer loop, or computed inside it only from constants,
    /// module names, and values bound before it (through copies, attribute and item loads,
    /// operators, displays, read-only builtins, and reading methods), and nothing in the outer
    /// loop changes one of those values through its names: no changing method, store, or
    /// deletion, no call that receives it, and no `yield` or `await`, after which other code
    /// may run.
    fn same_collection_each_time(&self, inner: &ForLoop<'_>, outer: &ForLoop<'_>) -> bool {
        let f = self.defs.f;
        let shape = &self.sizes.ix.shape;
        let in_outer = |b: BlockId| shape.in_loop(outer.index, b);
        // A string built in the loop is not followed: an f-string's IR drops its operands.
        let pure_step = |inst: &Inst| match &inst.kind {
            InstKind::Copy { .. }
            | InstKind::AttrLoad { .. }
            | InstKind::SubscriptLoad { .. }
            | InstKind::BinOp { .. } => true,
            InstKind::AllocBuiltin { kind, .. } => *kind != BuiltinKind::Str,
            InstKind::Call {
                callee_var,
                callee,
                args,
                kwargs,
                ..
            } => self.inert_builtin(*callee_var, callee, args, kwargs),
            InstKind::MethodCall { method, .. } => READING_METHODS.contains(&method.as_str()),
            _ => false,
        };
        let mut read = Vec::new();
        let found = walk::reach(
            self.budget,
            [inner.iterable],
            |v, out| {
                if let Some((b, inst)) = shape.defining(v)
                    && in_outer(b)
                {
                    out.extend(inst.kind.operands());
                }
            },
            |v| {
                read.push(v);
                match shape.def(v) {
                    Def::Param => walk::Visit::Prune,
                    Def::Phi(b, _) if !in_outer(b) => walk::Visit::Prune,
                    Def::Inst(b, _) if !in_outer(b) => walk::Visit::Prune,
                    Def::Inst(..) => match shape.inst(v) {
                        Some(inst)
                            if matches!(
                                inst.kind,
                                InstKind::Const { .. } | InstKind::LoadGlobal { .. }
                            ) =>
                        {
                            walk::Visit::Prune
                        }
                        Some(inst) if pure_step(inst) => walk::Visit::Expand,
                        _ => walk::Visit::Stop(()),
                    },
                    Def::Phi(..) | Def::None => walk::Visit::Stop(()),
                }
            },
        );
        if !matches!(found, Answer::Known(None)) {
            return false;
        }
        // The names of those values: every value they copy, or a phi of theirs takes (`rows =
        // ys` before the loop makes `ys` a name of `rows`), and every copy of those.
        let mut sources = Vec::new();
        let traced = walk::reach(
            self.budget,
            read,
            |v, out| match shape.def(v) {
                Def::Phi(b, i) => {
                    out.extend(f.block(b).phis[i as usize].incoming.iter().map(|(_, x)| *x));
                }
                _ => out.extend(shape.inst(v).and_then(|i| match i.kind {
                    InstKind::Copy { src, .. } => Some(src),
                    _ => None,
                })),
            },
            |v| {
                sources.push(v);
                walk::Visit::<()>::Expand
            },
        );
        // A walk past its budget leaves names out, so it establishes nothing.
        let complete = !traced.is_open();
        let names = forward_aliases(f, &sources);
        let named = |v: &VarId| names.contains(v);
        let changes = |inst: &Inst| match &inst.kind {
            InstKind::AttrStore { obj, .. }
            | InstKind::AttrDelete { obj, .. }
            | InstKind::SubscriptStore { obj, .. }
            | InstKind::SubscriptDelete { obj, .. } => named(obj),
            _ => self.runs_code_reaching(inst, &|v| named(&v)),
        };
        complete
            && !f
                .blocks
                .iter()
                .filter(|b| in_outer(b.id))
                .any(|b| b.insts.iter().any(changes))
    }
}
