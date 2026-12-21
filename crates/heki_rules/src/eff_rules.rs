//! Family 2 execution-effect rules: `EFF101`, `EFF105`, `EFF102`, `EFF103`, `EFF106`,
//! `EFF107`, `EFF109`, `EFF110`, `EFF112`, `EFF114`, `EFF115`, `EFF116`, `EFF201`.

use crate::allowance_uses::par;
use crate::allowance_uses::{AllowanceUses, EntryMarks};
use crate::mut_rules::{
    CallTargetText, CallTargets, ClassMembers, ContractTarget, FunctionMatcher, FunctionMatchers,
    GlobNames, MemberHolder, Membership, Overrides, References, SiteId, Subclasses, allows_fresh,
    call_verb, called_members, contract_places, counts_references, group_texts,
    helper_changes_field, hit_member, initializes_itself, member_text, parse_call_targets,
    parse_read_targets, parse_targets, project_classes, read_name, reports_unresolved, site_callee,
    split_item, write_attribute, write_hits,
};
use crate::opt_rules::{Creators, Sizes};
use crate::premises::{self, OpenCause};
use crate::{
    CheckContext, ModuleUnit, NamePart, RuleConfigError, RuleSelection, SitesByCaller,
    has_glob_syntax, split_last_dot,
};
use heki_ast::Span;
use heki_diagnostics::{
    Certainty, ContractEntry, Diagnostic, FoldKey, OpenPremise, OpenRecord, Reached, ReadAccess,
    UnresolvedCall, UnresolvedRead, UnresolvedSite, UnresolvedWrite,
};
use heki_effect::ProjectDecls;
use heki_effect::guards::{loop_bit, per_item_bit};
use heki_effect::resolver::{NoItems, PassedArgument};
use heki_effect::with_paths;
use heki_effect::{
    Access, AccessKind, Asker, BLOCKING_EFFECTS, BlindCall, BoundCallee, BoundaryReport, CallHop,
    CallSite, CallTarget, ClassOwner, ComputedRead, Construction, Delivery, EffectSummary,
    EntryKey, ExternalAccess, Facts, FuncKey, HopGap, MustGap, NewCond, PerItem, ReadKind, Runner,
    SiteEffect, SiteMust, TypeCtx, TypedFieldReadSite, TypedFieldWriteSite, Unresolved,
    UnresolvedAccessSite, UnresolvedWriteSite, WriteKind, anchors_call_site, boundary_reports_in,
    initializes_own_self,
};
use heki_env::{
    AttributeEntry, EffectBoundaryRule, FunctionEntry, HekiConfig, PassedTo, ScopeEntry,
};
pub(crate) use heki_ir::ItemOrigins;
use heki_ir::walk::ReadLog as _;
use heki_ir::walk::{self, Answer, Budget, FnShape, JoinMap, Or, Sparse, fixpoint};
use heki_ir::{BlockId, Carries, InstKind, IrFunction, ItemOrigin, ItemSource, Must, Progress};
use heki_kb::{
    EcosystemEntry, EffectiveEcosystemKb, EnvironmentAccess, EnvironmentWrite, ExecEffectKind,
    Nondeterminism, WaitKind,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, OnceLock};

/// The rules whose reports are split by the must-facts of execution effects
/// (`heki_effect::EffectSummary::must_exec`): an established report is exact, the rest
/// heuristic.
pub(crate) const MUST_EFFECT_RULES: &[&str] = &["EFF101", "EFF105", "EFF102", "EFF103", "DATA101"];

/// Modules whose own code is an ORM implementation (EFF103 is about ORM *users*).
const ORM_PACKAGES: &[&str] = &["sqlalchemy", "django.db", "sqlmodel"];
/// `boundary_reports_in` only reports call sites of the files it is given.
const REPORTS_OF_UNITS: &str = "boundary reports come from the checked files";

/// Whether a decorator of `s` decorates with `name`, on every branch of a conditional one: a
/// relaxation drops a report.
fn has_decorator(s: &EffectSummary, name: &str) -> bool {
    heki_ast::decorated_with(&s.decorators, &[name], heki_ast::Branches::Every)
}

/// Default context relaxations: CLI commands (`click` / `typer`), ASGI lifespans, and tests.
/// `relax_tests`: the test files of the project when `relax-async-in-tests` is on.
fn relaxed(
    s: &EffectSummary,
    key: &FuncKey,
    unit: &ModuleUnit<'_>,
    relax_tests: Option<&heki_env::TestFiles>,
) -> bool {
    let name = key.qualname.rsplit('.').next().unwrap_or(&key.qualname);
    if has_decorator(s, "command") {
        return true;
    }
    if has_decorator(s, "asynccontextmanager") && name.contains("lifespan") {
        return true;
    }
    relax_tests
        .is_some_and(|tests| heki_effect::code_kind::is_test_module(&unit.input.rel_path, tests))
}

/// The code of a boundary report: `EFF105` for the file system, `EFF101` otherwise.
fn boundary_code(r: &BoundaryReport) -> &'static str {
    if r.effect == ExecEffectKind::BlockingFs {
        "EFF105"
    } else {
        "EFF101"
    }
}

/// The tier of an `EFF101` or `EFF105` report: exact when whenever the call returns it has run
/// a wait for input or output (`BoundaryReport::must`), for `EFF105` on the file system.
fn boundary_tier(r: &BoundaryReport) -> Certainty {
    premises::tier(boundary_code(r), r.must.is_some() && waits_for_io(r.effect))
}

/// The half of `EFF101`'s "Waits" the effect decides: a wait for input or output, not for
/// another thread's progress.
fn waits_for_io(effect: ExecEffectKind) -> bool {
    effect.wait_kind() == Some(WaitKind::Io)
}

/// The premises of `EFF101`'s or `EFF105`'s claim a heuristic report leaves open: the steps of
/// its must-fact that do not hold along its chain (`BoundaryReport::gaps`), and the effect when
/// it is no wait for input or output.
fn boundary_open_premises(cx: &CheckContext<'_>, r: &BoundaryReport) -> Vec<OpenPremise> {
    let conditional = match boundary_code(r) {
        "EFF105" => &premises::CONDITIONAL_FILE_ACCESS,
        _ => &premises::CONDITIONAL_WAIT,
    };
    let mut open = chain_open_premises(cx, conditional, &r.chain, &r.gaps);
    if !waits_for_io(r.effect) {
        let last = r.chain.last().map(|h| cx.hop_location(h));
        open.push(premises::WAITS_ON_ANOTHER_THREAD.open_at(last, None));
    }
    debug_assert!(
        !open.is_empty(),
        "a heuristic boundary report records why it is not exact"
    );
    open
}

/// The open premises the gaps of a must-fact along `chain` stand for (each at its hop), with
/// `conditional` the cause of a last call whose effect the catalog makes conditional: "Waits"
/// for `EFF101`, "Touches the file system" for `EFF105`, "Sends" for `EFF103`, "Allocates" for
/// `EFF102`.
fn chain_open_premises(
    cx: &CheckContext<'_>,
    conditional: &'static OpenCause,
    chain: &[CallHop],
    gaps: &[HopGap],
) -> Vec<OpenPremise> {
    gaps.iter()
        .map(|g| {
            let (cause, about): (&'static OpenCause, Option<&FuncKey>) = match &g.gap {
                MustGap::NeverReturns => (&premises::NEVER_RETURNS, None),
                MustGap::NotOnEveryReturn => (&premises::NOT_MADE_ON_EVERY_RETURN, None),
                MustGap::IncompleteTargets => (&premises::INCOMPLETE_TARGETS, None),
                MustGap::UnlockedLibraryType => (&premises::UNLOCKED_LIBRARY_TYPE, None),
                MustGap::NotRunAtCall(target) => (&premises::NOT_RUN_AT_THE_CALL, target.as_ref()),
                MustGap::Decorated(target) => (&premises::DECORATED, Some(target)),
                MustGap::DefinedTwice(target) => (&premises::DEFINED_TWICE, Some(target)),
                MustGap::WithoutTheFact(target) => {
                    (&premises::IMPLEMENTATION_WITHOUT_THE_FACT, Some(target))
                }
                MustGap::Conditional => (conditional, None),
            };
            let at = chain.get(g.hop).map(|h| cx.hop_location(h));
            cause.open_at(at, about.map(|k| format!("`{}`", k.fqn())))
        })
        .collect()
}

/// The message of an exact `EFF101` or `EFF105` report: the call of `kind` (a waiting call, a
/// blocking filesystem call) the reported call is, the one each of the objects it may call is
/// or runs (`try: from requests import post`, `except ImportError: def post(...)`), the one it
/// always runs through helpers, or the one each implementation runs.
fn always_waits(function: &str, kind: &str, must: &SiteMust) -> String {
    match (must.chain.as_slice(), must.witnesses.as_slice()) {
        ([] | [_], witnesses @ [_, _, ..]) => format!(
            "`{function}` runs a {kind} on the event loop: {}",
            each_witness(witnesses)
        ),
        ([] | [_], _) => format!(
            "`{function}` runs the {kind} `{}` on the event loop",
            must.target()
        ),
        ([first, ..], [witness]) => format!(
            "`{}` always runs the {kind} `{}` on the event loop ({} down, on every path)",
            first.callee,
            witness.callee,
            match must.chain.len() - 1 {
                1 => "1 call".to_owned(),
                n => format!("{n} calls"),
            }
        ),
        ([first, ..], witnesses) => {
            let method = first.callee.rsplit('.').next().unwrap_or(&first.callee);
            format!(
                "`{method}` always runs a {kind} on the event loop: {}",
                each_witness(witnesses)
            )
        }
    }
}

/// The calls of several implementations' chains with the effect, each named with the function
/// that makes it.
fn each_witness(witnesses: &[Arc<CallHop>]) -> String {
    witnesses
        .iter()
        .map(|w| format!("`{}` (in `{}`)", w.callee, w.caller.qualname))
        .collect::<Vec<_>>()
        .join(" or ")
}

pub(crate) fn eff101_105(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !["EFF101", "EFF105"]
        .iter()
        .any(|code| cx.selection.is_enabled(code))
    {
        return;
    }
    let relax_tests = cx.relax_tests();
    let mut eff101: Vec<BoundaryReport> = Vec::new();
    let mut eff105: Vec<BoundaryReport> = Vec::new();
    // The boundaries of the checked files: all of them for `heki check`, the edited one for
    // the LSP engine.
    let reports = boundary_reports_in(
        cx.index,
        cx.units.iter().map(|u| u.input.path.as_path()),
        cx.must_explainer.as_ref(),
    );
    for r in reports {
        let code = boundary_code(&r);
        let unit = cx.unit(&r.path).expect(REPORTS_OF_UNITS);
        let relaxed_here = cx
            .index
            .summary(&r.function)
            .is_some_and(|s| relaxed(s, &r.function, unit, relax_tests));
        if !cx.enabled(code, unit) || relaxed_here {
            continue;
        }
        match code {
            "EFF105" => eff105.push(r),
            _ => eff101.push(r),
        }
    }
    for (code, reports) in [("EFF101", eff101), ("EFF105", eff105)] {
        for r in &reports {
            let unit = cx.unit(&r.path).expect(REPORTS_OF_UNITS);
            let (what, claimed) = if code == "EFF105" {
                ("the blocking filesystem call", "blocking filesystem call")
            } else {
                ("the blocking call", "waiting call")
            };
            // A call chain starts at a call or a property read; an iteration is named, as the
            // hop shows it as a call of the generator function.
            let iterating = match r.chain.first() {
                Some(h) if r.iterates => format!(" by iterating `{}`", h.callee),
                _ => String::new(),
            };
            let tier = boundary_tier(r);
            // An exact report names and folds by the call it claims: the end of the chain every
            // implementation runs, not of the shortest chain the heuristic tier found. It keys by
            // the shortest chain's call, as that tier does.
            let (message, chain, target) = match &r.must {
                Some(must) if tier == Certainty::Exact => (
                    always_waits(&r.function.qualname, claimed, must),
                    must.related(),
                    must.target(),
                ),
                _ => (
                    format!(
                        "`{}` reaches {what} `{}` on the event loop{iterating}",
                        r.function.qualname, r.root_cause
                    ),
                    r.chain.clone(),
                    r.root_cause.clone(),
                ),
            };
            // The blocking call a helper makes, where the chain goes through one: sites reaching
            // it share a fix. Each direct call of the API is a site of the API itself.
            let blocking: Vec<&CallHop> = match &r.must {
                _ if chain.len() < 2 => Vec::new(),
                // The reported call's own targets, when it runs one of several, are direct calls.
                Some(must) if tier == Certainty::Exact && !must.witnesses.is_empty() => {
                    (must.witnesses.iter())
                        .filter(|h| h.span != r.span || h.path != r.path)
                        .map(|h| &**h)
                        .collect()
                }
                _ => chain.last().into_iter().collect(),
            };
            let fold_key = FoldKey {
                text: format!("{target}|{}", effect_name(r.effect)),
                places: (blocking.iter())
                    .map(|h| heki_ast::Place::new(&h.path, h.span))
                    .collect(),
            };
            let open_premises = if cx.open_premises && tier == Certainty::Heuristic {
                boundary_open_premises(cx, r)
            } else {
                Vec::new()
            };
            if let Some(d) = cx.emit(
                out,
                code,
                unit,
                r.span,
                &r.function.qualname,
                target,
                message,
                Some(unblocking_help(r.effect).to_owned()),
                &chain,
            ) {
                d.certainty = tier.at_most(d.certainty);
                d.key_target = (d.target != r.root_cause.as_str()).then_some(r.root_cause.clone());
                d.fold_key = Some(fold_key);
                d.finding = claimed_finding(r, tier);
                d.claim_sinks = claimed_sinks(r, tier);
                d.open_records = open_premises.into_iter().map(OpenRecord::from).collect();
            }
        }
    }
}

/// What an `EFF101` or `EFF105` report claims ([`blocking_finding`]): the chain it shows and the
/// call ending it, for an exact report only a blocking call the reported call is itself. An
/// exact claim through helpers establishes that the blocking call runs, not that it runs through
/// the calls a boundary's chain shows: another implementation of a method, or a helper the
/// boundary allows, may make it.
fn claimed_finding(r: &BoundaryReport, tier: Certainty) -> Option<String> {
    let chain: Vec<&CallHop> = r.chain.iter().collect();
    let direct = r.must.as_ref().is_some_and(|must| must.chain.len() == 1);
    (tier == Certainty::Heuristic || direct)
        .then(|| blocking_finding(r.effect, &chain, &chain[chain.len().saturating_sub(1)..]))
}

/// The calls an exact claim that the call runs one of several names, the call each target
/// ends in ([`Diagnostic::claim_sinks`]); none for another report.
fn claimed_sinks(r: &BoundaryReport, tier: Certainty) -> Vec<String> {
    let one_of = r.must.as_ref().filter(|must| !must.witnesses.is_empty());
    let sinks = one_of
        .filter(|_| tier == Certainty::Exact)
        .map(SiteMust::sinks);
    sinks.into_iter().flatten().map(str::to_owned).collect()
}

/// What a report of blocking calls is about ([`Diagnostic::finding`]): the effect, each call of
/// the chain to it and each call with the effect, with their places. A report of one path never
/// stands for another path to the same call, nor for another call of the same function, either
/// of which may not run.
fn blocking_finding(effect: ExecEffectKind, chain: &[&CallHop], sinks: &[&CallHop]) -> String {
    let calls = |hops: &[&CallHop]| {
        (hops.iter())
            .map(|h| format!("{}@{}:{}", h.callee, h.path.display(), h.span.start))
            .collect::<Vec<_>>()
            .join(" > ")
    };
    format!("{}:{}|{}", effect_name(effect), calls(chain), calls(sinks))
}

/// Async boundaries reaching one blocking root cause are folded into the first beyond this many.
pub const ROOT_CAUSE_GROUP_THRESHOLD: usize = 10;

/// Root-Cause Grouping of output: when more than [`ROOT_CAUSE_GROUP_THRESHOLD`] of `diags`
/// share a rule, a certainty, and a [`Diagnostic::fold_key`], only the first (by path and
/// position) stays, with the count of the others in its message. Run on the reports that are
/// shown, after suppressions and baselines: each report is a site of its own for both. The
/// exact and the heuristic reports of a rule state different claims, so they never share a
/// group.
pub fn fold_root_causes(diags: &mut Vec<Diagnostic>) {
    let mut groups: BTreeMap<(&str, &str, &FoldKey), Vec<usize>> = BTreeMap::new();
    for (i, d) in diags.iter().enumerate() {
        if let Some(group) = fold_group(d) {
            groups.entry(group).or_default().push(i);
        }
    }
    let mut folded: FxHashMap<usize, usize> = FxHashMap::default();
    let mut dropped: FxHashSet<usize> = FxHashSet::default();
    for members in groups
        .into_values()
        .filter(|m| m.len() > ROOT_CAUSE_GROUP_THRESHOLD)
    {
        let first = *members
            .iter()
            .min_by_key(|&&i| (&diags[i].path, diags[i].span, &diags[i].qualname))
            .expect("a group has members");
        folded.insert(first, members.len() - 1);
        dropped.extend(members.into_iter().filter(|&i| i != first));
    }
    for (&i, &more) in &folded {
        let d = &mut diags[i];
        // An exact report's group shares the call each of its reports claims.
        let more = if d.rule_code == "EFF101" && d.certainty == Certainty::Exact {
            format!(
                " (+{more} more async call sites that always run `{}`)",
                d.target.as_str()
            )
        } else if d.rule_code == "MUT111" {
            format!(" (+{more} more functions reading it after the same writes)")
        } else {
            format!(" (+{more} more async call sites reaching the same blocking root cause)")
        };
        d.message.push_str(&more);
    }
    *diags = std::mem::take(diags)
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dropped.contains(i))
        .map(|(_, d)| d)
        .collect();
}

/// The group output may fold `d` into ([`fold_root_causes`]): its rule, its certainty, and its
/// [`Diagnostic::fold_key`].
fn fold_group(d: &Diagnostic) -> Option<(&str, &'static str, &FoldKey)> {
    let key = d.fold_key.as_ref()?;
    Some((&d.rule_code, d.certainty.word(), key))
}

/// Reports counted as output shows them once [`fold_root_causes`] folds them: a group of more
/// than [`ROOT_CAUSE_GROUP_THRESHOLD`] counts once. The counts of parts of the reports (the
/// files of a watch) add up ([`Self::add`]) before they are folded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldedCount {
    /// The reports of no group, by rule code.
    single: BTreeMap<String, usize>,
    groups: BTreeMap<(String, &'static str, FoldKey), usize>,
}

impl FoldedCount {
    pub fn of<'d>(reports: impl IntoIterator<Item = &'d Diagnostic>) -> Self {
        let mut count = Self::default();
        for d in reports {
            match fold_group(d) {
                Some((rule, certainty, key)) => {
                    let group = (rule.to_owned(), certainty, key.clone());
                    *count.groups.entry(group).or_default() += 1;
                }
                None => *count.single.entry(d.rule_code.clone()).or_default() += 1,
            }
        }
        count
    }

    pub fn add(&mut self, other: &Self) {
        for (rule, n) in &other.single {
            *self.single.entry(rule.clone()).or_default() += n;
        }
        for (group, n) in &other.groups {
            *self.groups.entry(group.clone()).or_default() += n;
        }
    }

    /// How many reports output shows.
    pub fn shown(&self) -> usize {
        self.by_rule().values().sum()
    }

    /// How many reports of each rule output shows, by rule code.
    pub fn by_rule(&self) -> BTreeMap<&str, usize> {
        let folded = |n: usize| if n > ROOT_CAUSE_GROUP_THRESHOLD { 1 } else { n };
        let mut counts: BTreeMap<&str, usize> = (self.single.iter())
            .map(|(rule, &n)| (rule.as_str(), n))
            .collect();
        for ((rule, _, _), &n) in &self.groups {
            *counts.entry(rule.as_str()).or_default() += folded(n);
        }
        counts
    }
}

/// What keeps the event loop running instead of a blocking call of effect `e`.
fn unblocking_help(e: ExecEffectKind) -> &'static str {
    match e {
        ExecEffectKind::Sleep => {
            "use `await asyncio.sleep(...)`, or offload it with `asyncio.to_thread`"
        }
        ExecEffectKind::BlockingDb => "offload it with `asyncio.to_thread`, or use an async driver",
        ExecEffectKind::BlockingSubprocess => {
            "offload it with `asyncio.to_thread`, or use `asyncio.create_subprocess_exec`"
        }
        ExecEffectKind::BlockingSync => {
            "offload it with `asyncio.to_thread`, or use the `asyncio` primitive (`asyncio.Lock`, `asyncio.Event`, `asyncio.Queue`)"
        }
        ExecEffectKind::BlockingFs => {
            "offload it with `asyncio.to_thread`, or use an async file API"
        }
        // Network I/O; the other effects never block (`ExecEffectKind::BLOCKING`).
        _ => "offload it with `asyncio.to_thread`, or use an async client",
    }
}

pub(crate) const fn effect_name(e: ExecEffectKind) -> &'static str {
    e.name()
}

/// The call with the effect, in parentheses, when the call a loop makes reaches it through
/// helpers (a direct call names it already).
fn through_helpers(chain: &[CallHop]) -> String {
    match chain {
        [_, .., last] => format!(" (`{}`)", last.callee),
        _ => String::new(),
    }
}

/// Shortest chain among `effects` carrying `kind`.
pub(crate) fn shortest(effects: &[SiteEffect], kind: ExecEffectKind) -> Option<&[CallHop]> {
    effects
        .iter()
        .filter(|e| e.effect == kind)
        .map(|e| e.chain.as_slice())
        .min_by_key(|c| c.len())
}

pub(crate) fn eff102_103(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    let want102 = cx.enabled("EFF102", unit);
    let want103 = cx.enabled("EFF103", unit)
        && !ORM_PACKAGES.iter().any(|p| {
            unit.input.module_name == *p || unit.input.module_name.starts_with(&format!("{p}."))
        })
        && !unit
            .input
            .rel_path
            .split('/')
            .any(|c| c == "migrations" || c == "alembic");
    if !want102 && !want103 {
        return;
    }
    let sites = cx.sites_by_span(unit);
    // The functions where a builtin calls a project callable once per item: their calls outside
    // loops may repeat too.
    let per_item_callers: FxHashSet<&str> = sites
        .all()
        .filter(|s| s.per_item.is_some())
        .map(|s| s.caller.qualname.as_str())
        .collect();
    let tcx = unit.type_ctx(cx);
    let no_types = FxHashMap::default();
    let constants = cx.fixed_constants(unit);
    let creators = Creators::new(cx, &tcx, &no_types, unit, &constants);
    let item_origins: std::cell::OnceCell<ItemOrigins<'_>> = std::cell::OnceCell::new();
    for f in &unit.input.ir.functions {
        if f.is_class_body {
            continue;
        }
        let key = CheckContext::key(unit, f);
        let per_item_calls = per_item_callers.contains(key.qualname.as_str());
        if f.loops.is_empty() && !per_item_calls {
            continue;
        }
        let migration_fn = f.name == "upgrade" || f.name == "downgrade";
        let wanted = |e: &SiteEffect| match e.effect {
            ExecEffectKind::UnpooledClientAlloc => want102,
            ExecEffectKind::DbQuery => want103 && !migration_fn,
            _ => false,
        };
        let sizes = Sizes::new(cx, &tcx, &no_types, FnShape::new(f), unit, &constants);
        let shape = &sizes.ix.shape;
        let resets = loop_resets::LoopResets::new(cx, shape, sites.of(&key.qualname));
        let mut data_sized: Vec<Option<bool>> = vec![None; f.loops.len()];
        // An iteration shares its span with the call producing the iterable: one report.
        let mut seen: FxHashSet<Span> = FxHashSet::default();
        let mut calls: Vec<LoopCall<'_>> = Vec::new();
        for bb in &f.blocks {
            let depth = shape.loop_depth(bb.id);
            if depth == 0 && !per_item_calls {
                continue;
            }
            // `for.iter` / `MakeIter` live in the preheader (depth 0), so they never get here.
            // Loops whose size the code fixes (small constant ranges and displays, retries,
            // daemon polling) are relaxed: a call is reported when some loop around it is
            // data-sized (the mask of those loops, as `SiteEffect::once_loops`), and the effect
            // does not run once per object across that loop (lazy initialization). A builtin
            // calling a callable once per item is one more loop, inside the others, as long as
            // the items it iterates.
            let mut data_loops: Option<u64> = None;
            for (index, inst) in bb.insts.iter().enumerate() {
                // Reading a property runs its getter (a call site at the read); iterating a
                // generator runs its body and iterating an object of a catalogued class its
                // `__iter__` (call sites at the iteration). Creating a generator expression
                // iterates its outermost iterable at once: only that catalogued `__iter__` counts
                // there, as the generator expression's body is a function of its own.
                let iteration = matches!(inst.kind, InstKind::MakeGenExpr { .. });
                if !iteration && !anchors_call_site(&inst.kind) {
                    continue;
                }
                let list = sites.at(&key.qualname, inst.span);
                if list.is_empty() || depth == 0 && list.iter().all(|s| s.per_item.is_none()) {
                    continue;
                }
                if !seen.insert(inst.span) {
                    continue;
                }
                let effects: Vec<(SiteEffect, &CallSite)> = list
                    .iter()
                    .filter(|s| !iteration || s.project_callees().is_empty())
                    .flat_map(|s| {
                        cx.index
                            .site_effects_in_loops(&unit.input.path, s, |bc, kept| {
                                resets.dropped(bb.id, &inst.kind, s, bc, kept)
                            })
                            .into_iter()
                            .map(|e| (e, *s))
                    })
                    .filter(|(e, _)| wanted(e))
                    .collect();
                if effects.is_empty() {
                    continue;
                }
                let around = *data_loops.get_or_insert_with(|| {
                    f.loops
                        .iter()
                        .enumerate()
                        .filter(|(i, lp)| {
                            shape.in_loop(*i, bb.id)
                                && *data_sized[*i]
                                    .get_or_insert_with(|| sizes.data_sized(lp, &creators))
                        })
                        .fold(0, |mask, (_, lp)| mask | loop_bit(lp))
                });
                // The shortest chain of an effect of `kind` that some data-sized loop runs on
                // every iteration, the builtin whose loop over its items does, and the call site
                // the chain starts at. A call on a loop's item that has the effect only through
                // some overrides of subclasses has it only on the items of those subclasses.
                let per_iteration = |kind: ExecEffectKind| {
                    let has = |site: &CallSite, bc: &BoundCallee| {
                        effects.iter().any(|(o, s)| {
                            std::ptr::eq(*s, site)
                                && o.effect == kind
                                && o.callee.as_ref() == Some(&bc.callee)
                        })
                    };
                    effects
                        .iter()
                        .filter(|(e, _)| e.effect == kind)
                        .filter_map(|(e, site)| {
                            let per_item = site.per_item.as_deref();
                            let items = per_item
                                .filter(|p| sizes.items_data_sized(inst, &p.items))
                                .map_or(0, |_| per_item_bit(depth));
                            let some_items = site.some_items_loops(|bc| has(site, bc));
                            let repeated = (around | items) & !e.once_loops & !some_items;
                            let by = per_item.filter(|_| repeated & items != 0);
                            (repeated != 0).then_some((e.chain.as_slice(), Repeats(by), *site))
                        })
                        .min_by_key(|(chain, _, _)| chain.len())
                };
                // The allocations go first: a call reported by both rules keeps the order of
                // its reports.
                for claim in [&CLIENT_PER_ITERATION, &QUERY_PER_ITERATION] {
                    if let Some((chain, repeats, chain_site)) = per_iteration(claim.effect) {
                        calls.push(LoopCall {
                            claim,
                            at: (bb.id, index),
                            span: inst.span,
                            chain: chain.to_vec(),
                            chain_site,
                            repeats,
                            sites: list,
                        });
                    }
                }
            }
        }
        if calls.is_empty() {
            continue;
        }
        let origins = item_origins.get_or_init(|| ItemOrigins::new(unit.input.ir));
        let verdicts = established_loop_calls(cx, unit, &tcx, f, origins, &calls);
        for (q, verdict) in calls.iter().zip(verdicts) {
            let code = q.claim.code;
            let tier = premises::tier(code, verdict.exact.is_some());
            // An exact report names the call it claims, and keys by the shortest chain's call, as
            // the heuristic tier does.
            let root = q.chain.last().map(|h| h.callee.clone()).unwrap_or_default();
            let (target, message, chain) = match &verdict.exact {
                Some(e) => (e.must.target(), e.message(q.claim), e.must.related()),
                None => (
                    root.clone(),
                    format!(
                        "`{}` {}{} {}",
                        q.chain[0].callee,
                        q.claim.heuristic_verb,
                        through_helpers(&q.chain),
                        q.repeats.every()
                    ),
                    q.chain.clone(),
                ),
            };
            let d = cx
                .emit(
                    out,
                    code,
                    unit,
                    q.span,
                    &key.qualname,
                    target,
                    message,
                    Some((q.claim.help)(&q.repeats)),
                    &chain,
                )
                .expect("the rule runs on the unit: it found no call otherwise");
            d.certainty = tier.at_most(d.certainty);
            d.key_target = (d.target != root.as_str()).then_some(root);
            debug_assert!(
                !cx.open_premises || tier == Certainty::Exact || !verdict.open.is_empty(),
                "a heuristic {code} report records why it is not exact"
            );
            d.open_records = verdict.open.into_iter().map(OpenRecord::from).collect();
        }
    }
}

/// What `EFF102` or `EFF103` claims of a call in a loop over data: that every iteration has the
/// effect, which the call has whenever it returns.
struct LoopClaim {
    code: &'static str,
    effect: ExecEffectKind,
    /// The cause of a last call whose effect the catalog makes conditional.
    conditional: &'static OpenCause,
    /// What the call does, in a heuristic report ("runs a database query").
    heuristic_verb: &'static str,
    /// What every iteration does, in an exact report ("sends a database statement").
    exact_verb: &'static str,
    help: fn(&Repeats<'_>) -> String,
}

/// `EFF102`'s claim: a client made on every iteration. A constructor that raised may have made
/// nothing, so only a call that returned counts (`ExecEffectKind::had_when_raised`).
const CLIENT_PER_ITERATION: LoopClaim = LoopClaim {
    code: "EFF102",
    effect: ExecEffectKind::UnpooledClientAlloc,
    conditional: &premises::CONDITIONAL_ALLOCATION,
    heuristic_verb: "allocates an unpooled client",
    exact_verb: "allocates an unpooled client",
    help: client_help,
};

/// `EFF103`'s claim: a statement sent on every iteration. A library call counts once it is
/// made, also when it raised: the statement goes out before the database answers.
const QUERY_PER_ITERATION: LoopClaim = LoopClaim {
    code: "EFF103",
    effect: ExecEffectKind::DbQuery,
    conditional: &premises::CONDITIONAL_STATEMENT,
    heuristic_verb: "runs a database query",
    exact_verb: "sends a database statement",
    help: query_help,
};

/// A call in a loop that may have the effect of its claim on every iteration (`EFF102`,
/// `EFF103`).
struct LoopCall<'s> {
    claim: &'static LoopClaim,
    /// The call's instruction (block, index).
    at: (BlockId, usize),
    span: Span,
    /// The shortest chain to the effect.
    chain: Vec<CallHop>,
    /// The call site `chain` starts at.
    chain_site: &'s CallSite,
    repeats: Repeats<'s>,
    /// The call sites at the instruction.
    sites: &'s [&'s CallSite],
}

/// What establishes an `EFF102` or `EFF103` report: the origins of the items the loop steps
/// through, and what the call has done whenever it returns.
struct EstablishedLoopCall {
    origins: DataOrigins,
    must: SiteMust,
}

/// The decision on one `EFF102` or `EFF103` claim ([`established_loop_calls`]): established,
/// or, when the run records them ([`CheckContext::open_premises`]), the premises it leaves open.
struct LoopVerdict {
    exact: Option<EstablishedLoopCall>,
    open: Vec<OpenPremise>,
}

/// Where the items of a loop over data come from, as a report names them
/// ([`data_origin`]).
pub(crate) struct DataOrigins {
    names: Vec<String>,
    /// Some origin carries only its count (`map(f, ids)`): the loop runs once for each of its
    /// items without stepping through them.
    counts_only: bool,
}

impl DataOrigins {
    /// "Origin" but the trip count, which `FnIndex::fixed_trips` decides: the origins of the items
    /// the loop `li` of function `f` steps through ([`ItemOrigins::of_loop`], charged to
    /// `budget`), or why they are not the data's (a cause of "Origin"): no items followed (a
    /// `while` loop, an iterable the walk does not decide, a budget spent), or the first source
    /// that is not the data's.
    pub(crate) fn of_loop_items(
        tcx: &TypeCtx<'_>,
        origins: &ItemOrigins<'_>,
        budget: &Budget,
        (f, li): (heki_ir::FunctionId, usize),
    ) -> Result<Self, &'static OpenCause> {
        let Answer::Known(found) = origins.of_loop(budget, f, li) else {
            return Err(&premises::NO_ITEMS_FOLLOWED);
        };
        let mut named = Vec::new();
        for o in found {
            data_origin(tcx, (origins, budget), o, MAX_PASSED_CALLS, &mut named)?;
        }
        let counts_only = named.iter().any(|(_, counted)| *counted);
        let mut names: Vec<String> = Vec::new();
        for (name, _) in named {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        (!names.is_empty())
            .then_some(Self { names, counts_only })
            .ok_or(&premises::NO_ITEMS_FOLLOWED)
    }

    /// "every iteration over parameter `ids`", or "every iteration, once for each item of
    /// parameter `ids`" for a count: what a message says repeats.
    pub(crate) fn every_iteration(&self) -> String {
        let named = self.names.join(" and ");
        if self.counts_only {
            format!("every iteration, once for each item of {named}")
        } else {
            format!("every iteration over {named}")
        }
    }

    /// The end of a clause [`Self::every_iteration`] opens in the middle of a sentence.
    pub(crate) fn clause_end(&self) -> &'static str {
        if self.counts_only { "," } else { "" }
    }
}

impl EstablishedLoopCall {
    fn message(&self, claim: &LoopClaim) -> String {
        let what = match (self.must.witnesses.as_slice(), self.must.chain.as_slice()) {
            ([witness], [first, _, ..]) => {
                format!("`{}` (through `{}`)", witness.callee, first.callee)
            }
            ([witness], _) => format!("`{}`", witness.callee),
            (witnesses, _) => each_witness(witnesses),
        };
        format!(
            "{}{} {}: {what}",
            self.origins.every_iteration(),
            self.origins.clause_end(),
            claim.exact_verb
        )
    }
}

/// Which of `calls` in `f` are established (`EFF102`, `EFF103`): the call has its claim's
/// effect whenever it returns ([`heki_effect::ProjectIndex::site_must`]: makes a client, sends a
/// statement) and runs on every iteration that completes of a loop around it, exception edges
/// included, whose items the data decides: a parameter or a part of one, or a catalog call's
/// rows, lines, directory entries, or the lines of its text (`heki_kb::EcosystemEntry::items`).
/// A loop whose trip count the code fixes is not one, at any count. When the run records open
/// premises, a claim that is not established says which, from the same steps: those of the
/// must-fact along the reported chain, and those of the loop around the call that leaves the
/// fewest open (the first such).
fn established_loop_calls(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    tcx: &TypeCtx<'_>,
    f: &IrFunction,
    origins: &ItemOrigins<'_>,
    calls: &[LoopCall<'_>],
) -> Vec<LoopVerdict> {
    let types = tcx.infer(f);
    let owner = "heki_rules::eff_rules::established_loop_calls";
    let budget = Budget::of_function(owner, f);
    let path = &unit.input.path;
    with_paths(tcx, f, &types, owner, |paths, ix| {
        // The premises of loop `li` for the call at `at` sending with `progress`, told to
        // `steps` ("Every iteration", then "Origin"): the items' origins when every one holds.
        let loop_steps = |li: usize,
                          at: (BlockId, usize),
                          progress: Progress,
                          steps: &mut dyn FnMut(&'static OpenCause) -> ControlFlow<()>|
         -> Option<DataOrigins> {
            let mut open = false;
            if paths.on_every_iteration(li, at, progress) != Answer::Known(Must::Every) {
                open = true;
                if steps(&premises::NOT_EVERY_ITERATION).is_break() {
                    return None;
                }
            }
            let call_items =
                &mut |inst: &heki_ir::Inst| tcx.bounded_items(&types, &|v| ix.shape.inst(v), inst);
            if !ix.fixed_trips(&f.loops[li], call_items).is_open() {
                open = true;
                if steps(&premises::FIXED_BY_THE_CODE).is_break() {
                    return None;
                }
            }
            match DataOrigins::of_loop_items(tcx, origins, &budget, (f.id, li)) {
                Ok(origins) => (!open).then_some(origins),
                Err(cause) => {
                    let _ = steps(cause);
                    None
                }
            }
        };
        let loops_around =
            |at: (BlockId, usize)| (0..f.loops.len()).filter(move |&li| ix.shape.in_loop(li, at.0));
        // The open premises of the loop around `q` that leaves the fewest open.
        let loop_open_premises = |q: &LoopCall<'_>, progress: Progress| {
            let mut fewest: Option<Vec<OpenPremise>> = None;
            for li in loops_around(q.at) {
                let mut open: Vec<OpenPremise> = Vec::new();
                // The loop's first instruction in the source: its header's, or for a `while`
                // loop whose test is a phi, its body's.
                let lp = &f.loops[li];
                let first = std::iter::once(&lp.header)
                    .chain(&lp.body)
                    .filter_map(|b| f.block(*b).insts.first())
                    .min_by_key(|i| i.span.start);
                let at = first
                    .map(|i| cx.related_at(path, i.span, "the loop around the call".to_owned()));
                loop_steps(li, q.at, progress, &mut |cause| {
                    let premise = cause.open_at(at.clone(), None);
                    if !open.contains(&premise) {
                        open.push(premise);
                    }
                    ControlFlow::Continue(())
                });
                if fewest.as_ref().is_none_or(|f| open.len() < f.len()) {
                    fewest = Some(open);
                }
            }
            fewest.unwrap_or_default()
        };
        calls
            .iter()
            .map(|q| {
                if let Some(by) = q.repeats.0 {
                    let open = cx.open_premises.then(|| {
                        let mut open = loop_chain_open_premises(cx, path, q);
                        let at = cx.related_at(path, q.span, "the call".to_owned());
                        let builtin = format!("`{}`", by.api);
                        open.push(premises::REPEATED_BY_A_BUILTIN.open_at(Some(at), Some(builtin)));
                        open
                    });
                    return LoopVerdict {
                        exact: None,
                        open: open.unwrap_or_default(),
                    };
                }
                let established = q
                    .sites
                    .iter()
                    .find_map(|s| cx.index.site_must(path, s, q.claim.effect).map(|m| (*s, m)));
                let Some((site, must)) = established else {
                    let open = cx.open_premises.then(|| {
                        let mut open = loop_chain_open_premises(cx, path, q);
                        open.extend(loop_open_premises(
                            q,
                            q.chain_site.progress_for(q.claim.effect),
                        ));
                        open
                    });
                    return LoopVerdict {
                        exact: None,
                        open: open.unwrap_or_default(),
                    };
                };
                let progress = site.progress_for(q.claim.effect);
                let exact = loops_around(q.at).find_map(|li| {
                    let origins = loop_steps(li, q.at, progress, &mut |_| ControlFlow::Break(()))?;
                    Some(EstablishedLoopCall {
                        origins,
                        must: must.clone(),
                    })
                });
                let open =
                    (exact.is_none() && cx.open_premises).then(|| loop_open_premises(q, progress));
                LoopVerdict {
                    exact,
                    open: open.unwrap_or_default(),
                }
            })
            .collect()
    })
}

/// The premises of `EFF102`'s or `EFF103`'s claim the must-fact of `q` leaves open along its
/// chain (`heki_effect::MustExplainer::gaps_along`).
fn loop_chain_open_premises(
    cx: &CheckContext<'_>,
    path: &Path,
    q: &LoopCall<'_>,
) -> Vec<OpenPremise> {
    let gaps = cx
        .must_explainer
        .as_ref()
        .map_or_else(Vec::new, |explainer| {
            explainer.gaps_along(path, q.chain_site, q.claim.effect, &q.chain)
        });
    chain_open_premises(cx, q.claim.conditional, &q.chain, &gaps)
}

/// The most project calls returning items of the argument they are passed
/// ([`heki_effect::resolver::PassedItems`]) that one origin is followed through
/// (`unique(ordered(ids))`); a value fed back through such a call (`xs = unique(xs)` in a loop)
/// meets the bound.
const MAX_PASSED_CALLS: usize = 4;

/// How a report names `origin` when the data decides the number of its items, and whether only
/// their count follows it, added to `named`: a parameter or a part of one, or a call whose
/// result's items the data decides ([`TypeCtx::call_items`]: a catalog call sizing its result,
/// `heki_kb::EcosystemEntry::items`, a project function returning such items, or a call handing
/// back what one of them returns), in the function the origin names (a generator expression's
/// loop reads its creator's iterable). A project function returning items of the argument it is
/// passed gives that argument's origins ([`passed_origins`], through at most `hops` such calls).
/// Otherwise why the data does not (a cause of "Origin"): a fixed collection, a method's receiver
/// or a call heki does not follow to such items, or a library call the catalog does not size.
pub(crate) fn data_origin(
    tcx: &TypeCtx<'_>,
    walk: (&ItemOrigins<'_>, &Budget),
    origin: ItemOrigin,
    hops: usize,
    named: &mut Vec<(String, bool)>,
) -> Result<(), &'static OpenCause> {
    let not_the_data = &premises::ITEMS_NOT_FROM_THE_DATA;
    let f = tcx.ir().function(origin.function);
    let param = |p: u8| {
        f.params
            .get(usize::from(p))
            .map(|p| p.name.as_str())
            .ok_or(not_the_data)
    };
    let counted = origin.carries == Carries::Count;
    let name = match origin.source {
        ItemSource::Param(p) => format!("parameter `{}`", param(p)?),
        ItemSource::ParamPart(p) => format!("a part of parameter `{}`", param(p)?),
        ItemSource::Call { block, index } => {
            let inst = usize::try_from(index)
                .ok()
                .and_then(|i| f.block(block).insts.get(i))
                .ok_or(not_the_data)?;
            let ix = walk.0.index(origin.function);
            let unsized_call = &premises::LIBRARY_CALL_WITHOUT_ITEMS;
            let called = match tcx.call_items_by_declarations(f, &|v| ix.shape.inst(v), inst) {
                Ok(called) => called,
                Err(NoItems::Passed(passed)) => {
                    return passed_origins(tcx, walk, origin, passed, hops, named);
                }
                Err(NoItems::NotFollowed) => return Err(not_the_data),
                Err(NoItems::Unsized) => return Err(unsized_call),
            };
            let items = called
                .items
                .read_through(origin.text, origin.dropped, counted)
                .ok_or(unsized_call)?;
            let what = items.named().ok_or(unsized_call)?;
            let returned = called
                .through
                .map(|key| format!(" that `{}` returns", key.fqn()))
                .unwrap_or_default();
            named.push((
                format!("{what} of `{}`{returned}", items.api),
                items.counted,
            ));
            return Ok(());
        }
        ItemSource::Receiver => return Err(not_the_data),
        ItemSource::Fixed => return Err(&premises::FIXED_BY_THE_CODE),
    };
    named.push((name, counted));
    Ok(())
}

/// The origins of the argument a project call returns items of (`for i in unique(ids)`), read
/// as the callee reads them and as the loop reads the call's result ([`data_origin`]), through at
/// most `hops` such calls. Pieces of pieces, and a count of items some of which may be left out,
/// name nothing.
fn passed_origins(
    tcx: &TypeCtx<'_>,
    walk: (&ItemOrigins<'_>, &Budget),
    call: ItemOrigin,
    passed: PassedArgument,
    hops: usize,
    named: &mut Vec<(String, bool)>,
) -> Result<(), &'static OpenCause> {
    let not_the_data = &premises::ITEMS_NOT_FROM_THE_DATA;
    let hops = hops.checked_sub(1).ok_or(not_the_data)?;
    let (origins, budget) = walk;
    let Answer::Known(found) = origins.of_value(budget, call.function, passed.argument) else {
        return Err(&premises::NO_ITEMS_FOLLOWED);
    };
    // Each origin read through a call is a step of the loop's walk.
    (budget.take(found.len()))
        .then_some(())
        .ok_or(&premises::NO_ITEMS_FOLLOWED)?;
    let read = passed.items;
    for o in found {
        let counted = [
            o.carries == Carries::Count,
            read.counted,
            call.carries == Carries::Count,
        ];
        let dropped = o.dropped || read.dropped || call.dropped;
        let counted = counted.contains(&true);
        if (o.text && call.text) || (dropped && counted) {
            return Err(not_the_data);
        }
        let read_through = ItemOrigin {
            carries: if counted {
                Carries::Count
            } else {
                Carries::Items
            },
            text: o.text || call.text,
            dropped,
            ..o
        };
        data_origin(tcx, walk, read_through, hops, named)?;
    }
    Ok(())
}

/// The advice of an `EFF102` report, which its message leaves out.
fn client_help(repeats: &Repeats<'_>) -> String {
    format!(
        "create one client or session before the {} and reuse it (a reused client keeps state \
         such as cookies from call to call)",
        repeats.ahead_of()
    )
}

/// The advice of an `EFF103` report, which its message leaves out.
fn query_help(repeats: &Repeats<'_>) -> String {
    format!(
        "before the {}, fetch only the keys it asks for, in batches below the driver's \
         bound-variable limit, and look the rows up in input order, keeping duplicates and \
         missing keys (never load the whole table for a few keys)",
        repeats.ahead_of()
    )
}

/// What repeats an effect `EFF102` / `EFF103` report: a data-sized loop around the call, or the
/// builtin calling the callee once per item (`sorted(xs, key=f)`).
struct Repeats<'s>(Option<&'s PerItem>);

impl Repeats<'_> {
    fn every(&self) -> String {
        match self.0 {
            Some(p) => format!(
                "for every item `{}` calls it with",
                p.api.strip_prefix("builtins.").unwrap_or(&p.api)
            ),
            None => "on every loop iteration".to_owned(),
        }
    }

    /// What the help moves the work in front of.
    fn ahead_of(&self) -> &'static str {
        match self.0 {
            Some(_) => "call",
            None => "loop",
        }
    }
}

mod escaping_input;
mod fanout_exclusive;
mod held_across_io;
mod lock_retaken;
mod loop_resets;
mod never_iterated;
mod path_held;
pub(crate) mod recursion_handlers;
mod retried_effects;
mod set_order_output;
mod unawaited_callables;
mod unlocked_writes;
mod unretained_task;
mod unshielded_cleanup;
mod yield_in_scope;

pub(crate) use escaping_input::Entries;
pub use unlocked_writes::GuardedView;

/// `EFF106` (opt-in): `await` / blocking network I/O while a sync lock or DB transaction is
/// held.
pub(crate) fn eff106(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    held_across_io::run(cx, unit, out);
}

/// `EFF107` (opt-in): a locally bound `asyncio.create_task` result that is never retained.
pub(crate) fn eff107(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    unretained_task::run(cx, unit, out);
}

/// `EFF109` (opt-in): a non-reentrant lock taken again while it is held.
pub(crate) fn eff109(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    lock_retaken::run(cx, unit, out);
}

/// `EFF110` (opt-in): an object allowing one operation at a time, used by tasks started
/// together.
pub(crate) fn eff110(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    fanout_exclusive::run(cx, unit, out);
}

/// `EFF112` (opt-in, over the whole index): the order of a set of strings reaches an output.
pub(crate) fn eff112(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    set_order_output::run(cx, out)
}

/// `EFF114` (opt-in): an `except` clause that turns the `RecursionError` of a call cycle into a
/// value.
pub(crate) fn eff114(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    recursion_handlers::run(cx, unit, out);
}

/// `EFF115` (opt-in): an `async def` handed to a library call that calls it without awaiting
/// what it returns.
pub(crate) fn eff115(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    unawaited_callables::run(cx, unit, out);
}

/// `EFF116` (opt-in): a call of a generator function whose generator nothing iterates.
pub(crate) fn eff116(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    never_iterated::run(cx, unit, out);
}

/// `EFF117` (heuristic): shared state a writer changes holding a thread lock, changed here
/// holding none, in code a thread can run (`view`: [`GuardedView::of`] the project).
pub(crate) fn eff117(
    cx: &CheckContext<'_>,
    view: &GuardedView,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    unlocked_writes::run(cx, view, unit, out);
}

/// `EFF118` (heuristic): a cleanup awaiting a call that reaches an AnyIO or Trio cancellation
/// checkpoint with no shield on the way.
pub(crate) fn eff118(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    unshielded_cleanup::run(cx, unit, out);
}

/// `EFF119` (opt-in, heuristic until certified): a `yield` of a plain generator while a cancel
/// scope of the running task is open.
/// `hand_ons`: [`heki_effect::ProjectIndex::hand_ons`], built once per check.
pub(crate) fn eff119(
    cx: &CheckContext<'_>,
    hand_ons: &heki_effect::task_scopes::HandedOn<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    yield_in_scope::run(cx, hand_ons, unit, out);
}

/// `EFF121` (opt-in, heuristic): a call raising on input from outside whose exception no
/// `except` takes on the way up to an entry point. `entries`: [`Entries::of`] the project,
/// built once per check.
pub(crate) fn eff121(
    cx: &CheckContext<'_>,
    entries: &Entries,
    unit: &ModuleUnit<'_>,
    out: &mut Vec<Diagnostic>,
) {
    escaping_input::run(cx, entries, unit, out);
}

/// `EFF124` (opt-in, heuristic): a second attempt of a call over the same input that repeats
/// what the first attempt did to state outliving both, or, silenced, loses what it never
/// reached.
pub(crate) fn eff124(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    retried_effects::run(cx, unit, out);
}

/// `EFF125` (opt-in): a path renamed, replaced or deleted while a handle of the function holds
/// it open, which Windows refuses.
pub(crate) fn eff125(
    cx: &CheckContext<'_>,
    unit: &crate::UnitRun<'_, '_>,
    out: &mut Vec<Diagnostic>,
) {
    path_held::run(cx, unit, out);
}

/// `forbid` tokens of `[[tool.heki.effect-boundaries]]` and the execution effects each one
/// forbids (`mutates-params` and the [`CatalogToken`]s forbid facts of another kind instead).
const FORBID_TOKENS: &[(&str, &[ExecEffectKind])] = &[
    ("blocking", BLOCKING_EFFECTS),
    ("blocking-net", &[ExecEffectKind::BlockingNet]),
    ("blocking-db", &[ExecEffectKind::BlockingDb]),
    ("blocking-fs", &[ExecEffectKind::BlockingFs]),
    ("blocking-subprocess", &[ExecEffectKind::BlockingSubprocess]),
    ("blocking-sync", &[ExecEffectKind::BlockingSync]),
    ("sleep", &[ExecEffectKind::Sleep]),
    ("mutates-params", &[]),
    (CatalogToken::ReadsEnvironment.name(), &[]),
    (CatalogToken::ReadsEnvironmentVariables.name(), &[]),
    (CatalogToken::ImportProbes.name(), &[]),
    (CatalogToken::WritesEnvironmentVariables.name(), &[]),
    (CatalogToken::Nondeterminism.name(), &[]),
];

/// The `forbid` tokens whose accesses the ecosystem catalog tags (and, for `import-probes`, the
/// imports inside a `try` taking an `ImportError`). A scope function's accesses are reported once
/// per token, under the token that forbids them ([`Boundary::forbids_environment`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CatalogToken {
    ReadsEnvironment,
    /// The part of `reads-environment` reading the environment variables of the process
    /// ([`EcosystemEntry::reads_environment_variables`]).
    ReadsEnvironmentVariables,
    ImportProbes,
    WritesEnvironmentVariables,
    Nondeterminism,
}

impl CatalogToken {
    const ALL: [Self; 5] = [
        Self::ReadsEnvironment,
        Self::ReadsEnvironmentVariables,
        Self::ImportProbes,
        Self::WritesEnvironmentVariables,
        Self::Nondeterminism,
    ];

    /// The token as `forbid` spells it, and as the target of its reports names it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::ReadsEnvironment => "reads-environment",
            Self::ReadsEnvironmentVariables => "reads-environment-variables",
            Self::ImportProbes => "import-probes",
            Self::WritesEnvironmentVariables => "writes-environment-variables",
            Self::Nondeterminism => "nondeterminism",
        }
    }
}

/// The execution effects the `forbid` tokens of `boundary` forbid, each with the place in
/// `forbid` of the first token forbidding it.
pub(crate) fn forbidden_effects(
    boundary: &EffectBoundaryRule,
) -> Result<BTreeMap<ExecEffectKind, usize>, RuleConfigError> {
    let mut effects = BTreeMap::new();
    for (position, token) in boundary.forbid.iter().enumerate() {
        let Some((_, kinds)) = FORBID_TOKENS.iter().find(|(t, _)| t == token) else {
            return Err(RuleConfigError::UnknownForbid {
                boundary: boundary.name.clone(),
                token: token.clone(),
                expected: FORBID_EXPECTED.as_str(),
                values: FORBID_NAMES.as_slice(),
            });
        };
        for &kind in *kinds {
            effects.entry(kind).or_insert(position);
        }
    }
    Ok(effects)
}

/// What a `forbid` token a release removed or renamed is now.
#[derive(Debug, Clone, Copy)]
pub(crate) enum OldForbid {
    /// Removed: the key whose list forbids what the token forbade.
    List(&'static str),
    /// Renamed: the token's new name.
    Renamed(&'static str),
}

/// The `forbid` tokens a release removed or renamed.
const OLD_FORBID_TOKENS: &[(&str, OldForbid)] = &[
    ("writes-targets", OldForbid::List("forbid-writes")),
    ("reads-targets", OldForbid::List("forbid-reads")),
    ("calls", OldForbid::List("forbid-calls")),
    (
        "writes-environment",
        OldForbid::Renamed(CatalogToken::WritesEnvironmentVariables.name()),
    ),
];

/// What the old `forbid` token `token` is now, if a release removed or renamed it.
pub(crate) fn old_forbid(token: &str) -> Option<OldForbid> {
    (OLD_FORBID_TOKENS.iter())
        .find(|(old, _)| *old == token)
        .map(|(_, now)| *now)
}

/// The tokens of [`FORBID_TOKENS`].
static FORBID_NAMES: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| FORBID_TOKENS.iter().map(|(t, _)| *t).collect());

/// `UnknownForbid::expected`, built from [`FORBID_TOKENS`].
static FORBID_EXPECTED: LazyLock<String> = LazyLock::new(|| {
    let tokens: Vec<String> = FORBID_NAMES.iter().map(|t| format!("`{t}`")).collect();
    format!("one of {}", tokens.join(", "))
});

/// The parts of one parsed `[[tool.heki.effect-boundaries]]` contract that its allowing keys
/// leave as they are: shared by the contract and its bare form ([`Boundary::bare`]).
#[derive(PartialEq)]
pub(crate) struct BoundaryContract {
    /// The contract's place among the effect boundaries ([`Diagnostic::contracts`]).
    index: usize,
    name: String,
    /// How a report names the contract ([`heki_env::contract_label`]).
    label: String,
    scopes: BoundaryScopes,
    /// The passed-to tables of the scopes, which select lambdas and functions ([`PassedTo`]).
    passed_to: Vec<PassedTo>,
    /// The forbidden execution effects, with the place in `forbid` of the token forbidding each
    /// ([`forbidden_effects`]).
    effects: BTreeMap<ExecEffectKind, usize>,
    /// The place in `forbid` of `mutates-params`.
    mutates_params: Option<usize>,
    /// Writes reported unless `allow_writes` names them (`forbid-writes`).
    forbid_writes: Vec<ContractTarget>,
    /// Reads reported unless `allow_reads` names them (`forbid-reads`).
    forbid_reads: Vec<ContractTarget>,
    /// `forbid-reads` as names of module attributes outside the project, by the same index.
    external_reads: FunctionMatchers,
    /// By the same index, `M` of an entry `M.*`: the module whose attributes it names, which is
    /// no attribute of it.
    read_holders: Vec<Option<NamePart>>,
    /// `forbid-calls` is not empty.
    calls: bool,
    forbid_calls: CallTargets,
    /// The references that count as calls of `forbid-calls` entries (`references`).
    references: References,
    note: Option<String>,
    /// `fresh-objects = "allow"`: writes constructing the object they write are allowed.
    allow_fresh: bool,
    /// The [`CatalogToken`]s of `forbid`, each with its place there.
    catalog_tokens: BTreeMap<CatalogToken, usize>,
    /// `unresolved = "report"`: what the boundary cannot judge in the reach is reported.
    report_unresolved: bool,
    /// What the class families of the glob read and write entries have of the names their globs
    /// may name on an object of unknown class, by list and place ([`Self::glob_names_of`]).
    glob_names: BTreeMap<EntryPlace, GlobNames>,
}

/// The allowing keys of one parsed `[[tool.heki.effect-boundaries]]` contract; empty in its bare
/// form ([`Boundary::bare`]).
#[derive(Default, PartialEq)]
pub(crate) struct BoundaryAllowances {
    allow_writes: Vec<ContractTarget>,
    allow_reads: Vec<ContractTarget>,
    /// `allow-reads` as names of module attributes outside the project, by the same index.
    external_allow_reads: Vec<FunctionMatcher>,
    allow_calls: Vec<FunctionMatcher>,
}

/// One `[[tool.heki.effect-boundaries]]` contract as parsed once per state of the index and the
/// declarations ([`crate::ProjectShared`]).
#[derive(PartialEq)]
pub(crate) struct ParsedBoundary {
    contract: Arc<BoundaryContract>,
    allowances: Arc<BoundaryAllowances>,
}

/// The parsed `effect-boundaries` contracts, or the first configuration error.
pub(crate) type ParsedBoundaries = Result<Arc<[ParsedBoundary]>, RuleConfigError>;

/// One `[[tool.heki.effect-boundaries]]` contract in a check: its allowances over the parts they
/// leave as they are, with what the check keeps of its searches.
struct Boundary {
    contract: Arc<BoundaryContract>,
    allowances: Arc<BoundaryAllowances>,
    /// The boundaries holding each function, for every boundary of the check, and this one's
    /// place among them.
    scopes_held: Rc<ScopeIndex>,
    place: usize,
    /// Whether the allowances name the member (`None`: any member) for every class of an
    /// entry's family, by allowance list, entry text, and member ([`Self::allows_unresolved`]).
    covered: RefCell<FxHashMap<CoverKey, bool>>,
    /// The allowances naming the member for some class of an entry's family, by the same key:
    /// what an access on an object of unknown class that the allowances cover marks, found once
    /// for the check ([`Self::allows_unresolved`]). Thousands of reads of one name would
    /// otherwise each ask every allowance about every class of a family of thousands.
    allowing: RefCell<FxHashMap<CoverKey, Vec<usize>>>,
    /// A step for each class [`Self::allowing`] asks an allowance about.
    allowing_steps: Budget,
    /// Whether each write entry may hold a function ([`ContractTarget::may_hold_function`]).
    functions: RefCell<FxHashMap<EntryPlace, bool>>,
    /// Where the entries that stop a forbidden effect are marked (`unused-allowances`).
    marks: EffectMarks,
    /// With marks on, the contract with its allowing keys empty: what a search past an allowed
    /// callee would find ([`Self::refuses`]).
    bare: Option<Box<Self>>,
    /// What the bare contract finds searching from a node ([`Self::finds`]).
    bare_finds: RefCell<FxHashMap<ReachNode, BareFound>>,
    /// The steps the searches with this contract may take together, as they walk: a node, each
    /// call site of it, and each project callee a site may call, followed or not (`None`: no
    /// limit). The bare contract's searches share one, in proportion to the project's call
    /// edges: allowed helpers calling each other, or each calling a function that calls many
    /// scope functions, would otherwise start a search each over everything below them. Past
    /// it, a search stops, and the entries it would have judged count as used.
    search_budget: Option<Budget>,
    /// The methods the calls on helpers' parameters run, resolved once for all its searches.
    parameter_methods: ParameterMethods,
    /// The states of the searches with this contract from which no fact for it is reachable,
    /// each with the most of `receiver_steps` their closure takes ([`Reach::keep_quiet`]). Kept
    /// for the check, whose searches expand such a state no more ([`Reach::search_from`]).
    quiet: RefCell<FxHashMap<ReachNode, usize>>,
    /// What its searches ask of the class hierarchy, read once per class for the check.
    families: ClassFamilies,
}

/// What the searches with one contract ask of the class hierarchy, each answer read once per
/// class for the check: every pair of a key and an object a chain of calls passes asks it of the
/// object's class and the class of a typed site, and every followed call of the class it passes.
/// A family of thousands of generated subclasses would otherwise be listed again for each.
struct ClassFamilies {
    /// By the class of a typed site: each class an instance of it may also be an instance of, in
    /// the MRO of the class or of one of its project subclasses ([`Self::share_instances`]).
    instances: RefCell<FxHashMap<String, FxHashSet<String>>>,
    /// By class: whether a target of the contract names one of its project subclasses
    /// ([`Self::names_subclass`]).
    named_below: RefCell<FxHashMap<String, bool>>,
    /// A step for each class these answers take into a family or read the name of.
    steps: Budget,
}

impl ClassFamilies {
    fn new() -> Self {
        Self {
            instances: RefCell::default(),
            named_below: RefCell::default(),
            steps: Budget::unmetered("eff_rules::ClassFamilies"),
        }
    }

    /// Whether a class derives from both the project class `class` and `other`: `other` is in
    /// the MRO of `class` or of one of its project subclasses.
    fn share_instances(&self, decls: &ProjectDecls, class: &str, other: &str) -> bool {
        // An object passed as the class or as a base of it may be an instance of the class itself.
        if decls.derives_from(class, other) {
            return true;
        }
        let other = decls.canonical(other);
        if let Some(kept) = self.instances.borrow().get(class) {
            return kept.contains(&other);
        }
        // An MRO holds every class its bases' MROs hold, so the family's MROs together hold the
        // family and the MRO of each base outside it. Each class is taken once: the subclasses of
        // a deep chain share their bases.
        let family: Vec<String> = std::iter::once(class.to_owned())
            .chain(decls.subclasses_of(class, Asker::Tests))
            .collect();
        self.steps.take(family.len());
        let mut instances: FxHashSet<String> = family.iter().map(|c| decls.canonical(c)).collect();
        for base in family.iter().flat_map(|c| decls.direct_bases(c)) {
            if !instances.contains(&base) {
                let mro = decls.mro_of(&base);
                self.steps.take(mro.len());
                instances.extend(mro);
            }
        }
        let shared = instances.contains(&other);
        self.instances
            .borrow_mut()
            .insert(class.to_owned(), instances);
        shared
    }

    /// Whether `named` holds one of the project subclasses of `class`.
    fn names_subclass(
        &self,
        decls: &ProjectDecls,
        class: &str,
        named: impl Fn(&str) -> bool,
    ) -> bool {
        if let Some(&kept) = self.named_below.borrow().get(class) {
            return kept;
        }
        let subclasses = decls.subclasses_of(class, Asker::Tests);
        self.steps.take(subclasses.len());
        let names = subclasses.iter().any(|sub| named(sub));
        self.named_below
            .borrow_mut()
            .insert(class.to_owned(), names);
        names
    }
}

/// The call site of the method a call on a helper's parameter runs, by helper, call (its place
/// among the helper's blind calls), and receiver class with whether a construction rules out
/// subclass overrides ([`Reach::parameter_methods`]); `None` when the search cannot follow the
/// method there. A scope passing several classes into a chain of helpers makes a node of each
/// helper per class, and the scopes of a contract reach the same helpers: the method is resolved
/// once per check, not once per node of each search. Each search still counts every call it
/// asks about against its own budget, so where a search stops does not depend on the searches
/// before it.
#[derive(Default)]
struct ParameterMethods {
    resolved: RefCell<FxHashMap<FuncKey, ResolvedMethods>>,
}

/// The methods of one helper's blind calls ([`ParameterMethods`]), by call and receiver class.
type ResolvedMethods = FxHashMap<(usize, Arc<str>, bool), Option<Rc<CallSite>>>;

impl ParameterMethods {
    /// The method the blind call `call` (the `k`th) of `func` runs on an instance of `class`
    /// (`exact`: a construction rules out subclass overrides), when every function it may be is
    /// summarized.
    fn resolve(
        &self,
        cx: &CheckContext<'_>,
        (func, k, call): (&FuncKey, usize, &BlindCall),
        (class, exact): (&Arc<str>, bool),
    ) -> Option<Rc<CallSite>> {
        let key = (k, Arc::clone(class), exact);
        if let Some(site) = self.resolved.borrow().get(func).and_then(|by| by.get(&key)) {
            return site.clone();
        }
        let site = call
            .parameter_method(cx.decls, cx.kb, func, (class.as_ref(), exact))
            .filter(|site| {
                (site.project_callees().iter()).all(|bc| cx.index.summary(&bc.callee).is_some())
            })
            .map(Rc::new);
        let mut resolved = self.resolved.borrow_mut();
        let by_call = resolved.entry(func.clone()).or_default();
        by_call.insert(key, site.clone());
        site
    }
}

impl std::ops::Deref for Boundary {
    type Target = BoundaryContract;

    fn deref(&self) -> &Self::Target {
        &self.contract
    }
}

/// The marks of the allowing keys of an effect boundary (`unused-allowances`).
#[derive(Debug, Default)]
struct EffectMarks {
    callees: EntryMarks,
    writes: EntryMarks,
    reads: EntryMarks,
}

impl EffectMarks {
    fn of(uses: Option<&AllowanceUses>, index: usize) -> Self {
        let marks = |key| AllowanceUses::marks(uses, "effect-boundaries", index, key);
        Self {
            callees: marks("allow-calls"),
            writes: marks("allow-writes"),
            reads: marks("allow-reads"),
        }
    }

    fn is_on(&self) -> bool {
        self.callees.is_on() || self.writes.is_on() || self.reads.is_on()
    }
}

/// Whether an entry names `key`, its qualname, or a module / class / function containing it
/// ([`FunctionMatcher::encloses`]).
pub(crate) fn names_function(entries: &[FunctionMatcher], key: &FuncKey) -> bool {
    entries.iter().any(|p| p.encloses(key))
}

/// The functions a call passes that a contract's scopes select, by module and qualname.
#[derive(Default, PartialEq)]
struct PassedScopes(BTreeMap<String, BTreeSet<String>>);

impl<'k> FromIterator<&'k FuncKey> for PassedScopes {
    fn from_iter<I: IntoIterator<Item = &'k FuncKey>>(keys: I) -> Self {
        let mut by_module = BTreeMap::<String, BTreeSet<String>>::new();
        for key in keys {
            by_module
                .entry(key.module.clone())
                .or_default()
                .insert(key.qualname.clone());
        }
        Self(by_module)
    }
}

impl PassedScopes {
    /// Whether `key` is a selected function or a function or lambda nested in one, as for a scope
    /// entry naming the function ([`FunctionMatcher::encloses`]).
    fn encloses(&self, key: &FuncKey) -> bool {
        (self.0.get(key.module.as_str()))
            .is_some_and(|names| crate::with_prefixes(&key.qualname).any(|q| names.contains(q)))
    }
}

/// The entries of an `effect-boundaries` `scopes` list, split into the passed-to tables and the
/// entries naming places ([`scope_entries`]), each in the order of the list.
pub(crate) fn split_scopes(scopes: &[ScopeEntry]) -> (Vec<&PassedTo>, Vec<FunctionEntry>) {
    let passed = scopes.iter().filter_map(ScopeEntry::passed_to).collect();
    (
        passed,
        scopes
            .iter()
            .filter_map(ScopeEntry::code)
            .cloned()
            .collect(),
    )
}

/// The matchers of the entries of a key covering the scopes nested in what it names (`scopes`,
/// `exclude`, `allow-calls`; [`FunctionMatcher::entry`]): patterns and function tables.
pub(crate) fn scope_entries<E: Clone + Into<FunctionEntry>>(
    entries: &[E],
    context: &'static str,
    overrides: Overrides<'_, '_>,
) -> Result<Vec<FunctionMatcher>, RuleConfigError> {
    (entries.iter())
        .map(|e| FunctionMatcher::entry(&e.clone().into(), context, overrides, true))
        .collect()
}

/// The code the entries of an effect boundary's `scopes` hold, less what its `exclude` takes out
/// of every one of them: an `exclude` entry takes out the code nested in what it names too, as
/// the `exclude` of a table of `scopes` does.
#[derive(PartialEq)]
pub(crate) struct BoundaryScopes {
    /// The entries naming places.
    places: Vec<FunctionMatcher>,
    /// The functions other than lambdas the passed-to tables select: what the calls pass to a
    /// parameter ([`passed_functions`]).
    passed: PassedScopes,
    exclude: Vec<FunctionMatcher>,
}

impl BoundaryScopes {
    /// The entries of `boundary`'s `scopes` naming places, and its `exclude`, parsed in this
    /// order: the passed-to tables select nothing here.
    pub(crate) fn of(
        boundary: &EffectBoundaryRule,
        overrides: Overrides<'_, '_>,
    ) -> Result<Self, RuleConfigError> {
        let (_, places) = split_scopes(&boundary.scopes);
        Ok(Self {
            places: scope_entries(&places, "effect-boundaries.scopes", overrides)?,
            passed: PassedScopes::default(),
            exclude: scope_entries(&boundary.exclude, "effect-boundaries.exclude", overrides)?,
        })
    }

    /// Whether a function or module body is in the boundary: a scope naming a module (`pkg.gen`,
    /// `pkg.*`) holds its body.
    pub(crate) fn hold(&self, key: &FuncKey) -> bool {
        (names_function(&self.places, key) || self.passed.encloses(key)) && !self.leaves_out(key)
    }

    /// Whether `exclude` takes `key` out of the boundary.
    fn leaves_out(&self, key: &FuncKey) -> bool {
        names_function(&self.exclude, key)
    }
}

impl BoundaryContract {
    /// A function or module body of the boundary's scopes ([`BoundaryScopes::hold`]).
    fn in_scope(&self, key: &FuncKey) -> bool {
        self.scopes.hold(key)
    }

    /// The entries the boundary judges reads by (`forbid-reads`), each with its list and place.
    fn read_entries(&self) -> impl Iterator<Item = (EntryPlace, &ContractTarget)> {
        (self.forbid_reads.iter().enumerate()).map(|(k, t)| (("forbid-reads", k), t))
    }

    /// The entries the boundary judges writes by (`forbid-writes`), each with its list and
    /// place.
    fn write_entries(&self) -> impl Iterator<Item = (EntryPlace, &ContractTarget)> {
        (self.forbid_writes.iter().enumerate()).map(|(k, t)| (("forbid-writes", k), t))
    }

    /// What the class families of the glob read and write entries have of the names their globs
    /// may name on an object of unknown class ([`ContractTarget::glob_names`]).
    fn glob_names_of(
        &self,
        members: &ClassMembers<'_>,
        decls: &ProjectDecls,
    ) -> BTreeMap<EntryPlace, GlobNames> {
        (self.read_entries().chain(self.write_entries()))
            .filter_map(|(place, t)| Some((place, t.glob_names(members, decls)?)))
            .collect()
    }
}

/// The boundaries of a check whose scopes hold each function ([`BoundaryContract::in_scope`]),
/// found once per function for all of them: a boundary whose every scope entry ends in a
/// literal name ([`FunctionMatcher::enclosing_last`]) is tried only on the functions with that
/// name among the dotted names of their fqn, spelled either way.
struct ScopeIndex {
    contracts: Vec<Arc<BoundaryContract>>,
    /// The boundaries (by place) with a scope entry ending in each literal name.
    by_name: FxHashMap<String, Vec<usize>>,
    /// The boundaries tried on every function: those with an entry ending in a glob, and those
    /// selecting the functions calls pass.
    every: Vec<usize>,
    /// The boundaries holding each function asked about, one bit per place.
    held: RefCell<FxHashMap<FuncKey, Box<[u64]>>>,
}

impl ScopeIndex {
    fn new(contracts: Vec<Arc<BoundaryContract>>) -> Self {
        let mut by_name: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        let mut every = Vec::new();
        for (place, b) in contracts.iter().enumerate() {
            let lasts: Option<Vec<&str>> = (b.scopes.places.iter())
                .map(FunctionMatcher::enclosing_last)
                .collect();
            match lasts {
                Some(lasts) if b.scopes.passed.0.is_empty() => {
                    for last in lasts {
                        let places = by_name.entry(last.to_owned()).or_default();
                        if places.last() != Some(&place) {
                            places.push(place);
                        }
                    }
                }
                _ => every.push(place),
            }
        }
        Self {
            contracts,
            by_name,
            every,
            held: RefCell::default(),
        }
    }

    /// Whether the scopes of the boundary at `place` hold `key`.
    fn scope_holds(&self, place: usize, key: &FuncKey) -> bool {
        if let Some(bits) = self.held.borrow().get(key) {
            return bits[place / 64] >> (place % 64) & 1 != 0;
        }
        let bits = self.places_of(key);
        let held = bits[place / 64] >> (place % 64) & 1 != 0;
        self.held.borrow_mut().insert(key.clone(), bits);
        held
    }

    /// The boundaries whose scopes hold `key`, one bit per place.
    fn places_of(&self, key: &FuncKey) -> Box<[u64]> {
        let mut tried = self.every.clone();
        let fqn = key.fqn();
        for (spelled, _) in crate::def_spellings(&fqn, &key.qualname) {
            for name in spelled.split('.') {
                tried.extend(self.by_name.get(name).into_iter().flatten());
            }
        }
        tried.sort_unstable();
        tried.dedup();
        let mut bits = vec![0u64; self.contracts.len().div_ceil(64)].into_boxed_slice();
        // Named through its type: `Boundary::in_scope` reads this index.
        for place in tried {
            if BoundaryContract::in_scope(&self.contracts[place], key) {
                bits[place / 64] |= 1 << (place % 64);
            }
        }
        bits
    }
}

impl Boundary {
    /// [`BoundaryContract::in_scope`], from the check's [`ScopeIndex`].
    fn in_scope(&self, key: &FuncKey) -> bool {
        self.scopes_held.scope_holds(self.place, key)
    }

    /// Whether `allow-calls` names the project function `key`.
    fn allows_callee(&self, key: &FuncKey) -> bool {
        names_function(&self.allowances.allow_calls, key)
    }

    /// Whether `allow-calls` names the methods of the type the receiver of `site` is typed with
    /// that the call runs through it ([`CallSite::through_type`]): a protocol's method, or a
    /// class's own method that subclasses override. The call is then allowed whatever
    /// implementation runs, as one of a function the entry names is.
    fn allows_through(&self, site: &CallSite) -> bool {
        let mut through = site.through_type().peekable();
        through.peek().is_some() && through.all(|k| self.allows_callee(k))
    }

    /// A Layer 2 symbol (or one of its modules / classes) that `allow-calls` names.
    fn allows_symbol(&self, cx: &CheckContext<'_>, symbol: &str) -> bool {
        self.allows_named(cx, symbol, symbol)
    }

    /// Whether an `allow-calls` entry names `name`, read as `qualname` (a Layer 2 symbol, or a
    /// constructed class), or what holds it: a string naming it, or a function table selecting
    /// the project class `name` is ([`FunctionMatcher::encloses_def`]).
    fn allows_named(&self, cx: &CheckContext<'_>, name: &str, qualname: &str) -> bool {
        self.naming_callee(cx, name, qualname).next().is_some()
    }

    /// The places of the `allow-calls` entries naming `name` ([`Self::allows_named`]): as written,
    /// or, for a symbol outside the project (`name` and `qualname` are then one), under another
    /// name of the library class the entry names ([`FunctionMatcher::outside_names`]).
    fn naming_callee(
        &self,
        cx: &CheckContext<'_>,
        name: &str,
        qualname: &str,
    ) -> impl Iterator<Item = usize> {
        let outside = name == qualname;
        (self.allowances.allow_calls.iter().enumerate())
            .filter(move |(_, p)| {
                p.encloses_def(cx.decls, name, qualname) || outside && p.encloses_outside(name)
            })
            .map(|(position, _)| position)
    }

    /// Whether `allow-calls` names everything `site` calls: the methods of the type its
    /// receiver is typed with that it runs through it ([`Self::allows_through`]), the class it
    /// constructs (or one of its modules / classes), or each of its project callees.
    fn allows_call(&self, cx: &CheckContext<'_>, site: &CallSite) -> bool {
        if self.allows_through(site) {
            return true;
        }
        match &site.constructs {
            Some(class) => {
                self.allows_named(cx, class, cx.decls.class_qualname(class).unwrap_or(class))
            }
            // A call heki knows only by its declaration runs no method an entry could name.
            None if site.project_callees().is_empty() => site.declared().is_empty(),
            None => (site.project_callees().iter()).all(|bc| self.allows_callee(&bc.callee)),
        }
    }

    /// The contract with its allowing keys empty, marking nothing.
    fn new(contract: Arc<BoundaryContract>, (scopes_held, place): (Rc<ScopeIndex>, usize)) -> Self {
        Self {
            contract,
            allowances: Arc::default(),
            scopes_held,
            place,
            covered: RefCell::default(),
            allowing: RefCell::default(),
            allowing_steps: Budget::unmetered("eff_rules::Boundary::allowing"),
            functions: RefCell::default(),
            marks: EffectMarks::default(),
            bare: None,
            bare_finds: RefCell::default(),
            search_budget: None,
            parameter_methods: ParameterMethods::default(),
            quiet: RefCell::default(),
            families: ClassFamilies::new(),
        }
    }

    /// Take `steps` of the budget of the searches with this contract ([`Self::search_budget`]):
    /// `false` once it is spent.
    fn takes(&self, steps: usize) -> bool {
        (self.search_budget.as_ref()).is_none_or(|budget| budget.take(steps))
    }

    /// Mark the `allow-calls` entries naming the project function `key`
    /// ([`Self::allows_callee`]).
    fn mark_callee(&self, key: &FuncKey) {
        let named =
            (self.allowances.allow_calls.iter().enumerate()).filter(|(_, p)| p.encloses(key));
        named.for_each(|(position, _)| self.marks.callees.set(position));
    }

    /// Mark the `allow-calls` entries naming `name` within `qualname` ([`Self::allows_named`]): a
    /// Layer 2 symbol ([`Self::allows_symbol`]), or a constructed class ([`Self::allows_call`]).
    fn mark_named(&self, cx: &CheckContext<'_>, name: &str, qualname: &str) {
        let named = self.naming_callee(cx, name, qualname);
        named.for_each(|position| self.marks.callees.set(position));
    }

    /// Whether `allow-calls` names everything `site` calls ([`Self::allows_call`]), marking
    /// the entries naming what it calls (the declaration, the constructed class, each project
    /// callee) when the boundary would note a call of its call targets there.
    fn stops_call(&self, cx: &CheckContext<'_>, site: &CallSite) -> bool {
        if !self.allows_call(cx, site) {
            return false;
        }
        if self.marks.is_on() && !self.forbid_calls.called(cx.decls, site).is_empty() {
            let callees = site.project_callees().iter().map(|bc| &bc.callee);
            site.through_type()
                .chain(callees)
                .for_each(|k| self.mark_callee(k));
            if let Some(class) = &site.constructs {
                self.mark_named(cx, class, cx.decls.class_qualname(class).unwrap_or(class));
            }
        }
        true
    }

    /// Judge the callees the search refused ([`Reach::refused`]): when the bare contract finds
    /// anything searching on from one, a change of a parameter only through what the call
    /// passes it of the scope function's ([`Refused::passed`]), the entries refusing it are used.
    fn judge_refused(
        &self,
        cx: &CheckContext<'_>,
        sites: (&SitesByCaller<'_>, &SitesByCaller<'_>),
        refused: &[Refused],
    ) {
        let Some(bare) = self.bare.as_deref() else {
            return;
        };
        for r in refused {
            if (self.finds(cx, (sites, bare), r.node.clone(), r.span)).through(&r.passed) {
                r.refusing.iter().for_each(|k| self.mark_callee(k));
            }
        }
    }

    /// What the bare contract finds searching from `node`, once per node and within its budget.
    fn finds<'s>(
        &self,
        cx: &CheckContext<'_>,
        (sites, bare): ((&SitesByCaller<'s>, &SitesByCaller<'s>), &Self),
        node: ReachNode,
        span: Span,
    ) -> BareFound {
        if let Some(&found) = self.bare_finds.borrow().get(&node) {
            return found;
        }
        let found = Self::bare_search(cx, bare, |bare| {
            Reach::search_from(
                cx,
                sites,
                bare,
                (node.clone(), span),
                (RootCode::Whole, None),
            )
        });
        self.bare_finds.borrow_mut().insert(node, found);
        found
    }

    /// What the search `run` makes with the bare contract finds, within the budget of its
    /// searches ([`Self::search_budget`]): anything, once it is spent (the search does not run,
    /// or stops where it spent it).
    fn bare_search<'a>(
        cx: &CheckContext<'_>,
        bare: &Self,
        run: impl FnOnce(&Self) -> Reach<'a>,
    ) -> BareFound {
        if !bare.takes(0) {
            return BareFound::ANYTHING;
        }
        run(bare).bare_found(cx, bare)
    }

    /// Which facts of a project callee count at `site`, run where the site's caller runs
    /// `into` ([`heki_effect::ProjectIndex::delivery`]): `allow-calls` names neither the
    /// callee whose body runs nor the function iterating its result (`SiteRole::Through`). A
    /// function returning a generator is not checked itself: its own body does not run there.
    /// A callee run on a worker (`Runner::Worker`) counts: what it does happens, on another
    /// thread or process; only its blocking calls do not ([`Place::hides`]). A worker whose
    /// coroutine the caller never runs never starts (`CallSite::worker_unstarted`).
    fn counts<'s>(
        &self,
        cx: &CheckContext<'_>,
        site: &'s CallSite,
        callee: &FuncKey,
        into: Facts,
    ) -> Option<heki_effect::Delivery<'s>> {
        if site.worker_unstarted {
            return None;
        }
        let s = cx.index.summary(callee)?;
        let d = cx.index.delivery(site, s).filter(|d| d.into == into)?;
        let runs_body = d.from == s.body_facts();
        let allowed = runs_body && (self.allows_callee(callee) || self.allows_through(site))
            || d.via.is_some_and(|p| self.allows_callee(p));
        (!allowed).then_some(d)
    }

    /// Either the generator or the function iterating it can allow a write, and so can the
    /// methods of the receiver's type a call runs through ([`Self::allows_through`]). A function
    /// returning the generator runs its own body at a different site.
    fn refusing_callees(
        &self,
        cx: &CheckContext<'_>,
        site: &CallSite,
        callee: &FuncKey,
        d: &Delivery<'_>,
    ) -> Vec<FuncKey> {
        let runs_body = cx
            .index
            .summary(callee)
            .is_some_and(|s| d.from == s.body_facts());
        let through = (runs_body && self.allows_through(site)).then(|| site.through_type());
        (runs_body.then_some(callee).into_iter())
            .chain(through.into_iter().flatten())
            .chain(d.via)
            .cloned()
            .collect()
    }

    /// [`Self::counts`] of the body of `callee` at `site`; with `past`, a callee the contract
    /// there refuses goes to its list.
    fn counts_past<'s>(
        &self,
        cx: &CheckContext<'_>,
        site: &'s CallSite,
        callee: &FuncKey,
        past: Option<(&Boundary, &RefCell<Vec<FuncKey>>)>,
    ) -> Option<heki_effect::Delivery<'s>> {
        let d = self.counts(cx, site, callee, Facts::Body)?;
        if let Some((contract, refused)) = past
            && contract.counts(cx, site, callee, Facts::Body).is_none()
        {
            (refused.borrow_mut()).extend(contract.refusing_callees(cx, site, callee, &d));
        }
        Some(d)
    }

    /// Whether the search enters a project callee: its facts count and, when its own body runs,
    /// it is not another function of the scopes (that one reports its own violations).
    fn follows<'s>(
        &self,
        cx: &CheckContext<'_>,
        site: &'s CallSite,
        callee: &FuncKey,
        into: Facts,
    ) -> Option<heki_effect::Delivery<'s>> {
        let d = self.counts(cx, site, callee, into)?;
        let own_body = cx
            .index
            .summary(callee)
            .is_some_and(|s| d.from == s.body_facts());
        (!(own_body && self.in_scope(callee))).then_some(d)
    }

    /// The container `Class.attr` of the entry targets (`Class.attr["key"]`) of `forbid-writes`
    /// the boundary judges the item write `w` by, when it names some for the written attribute
    /// and `allow_writes` allows no write of the whole container, with the list and place of the
    /// first such entry. `own_init` leaves out a class's own initialization.
    fn names_entries_of(
        &self,
        w: &TypedFieldWriteSite,
        own_init: &dyn Fn(&ContractTarget) -> bool,
        allow_writes: &[ContractTarget],
    ) -> Option<(String, (&'static str, usize))> {
        let allowed =
            (allow_writes.iter()).any(|a| a.key.is_none() && a.matches(&w.class_qualname, &w.attr));
        let ((key, position), entry) = self.write_entries().find(|(_, t)| {
            t.key.is_some() && t.matches(&w.class_qualname, &w.attr) && !own_init(t)
        })?;
        // `Class.attr` of `Class.attr["key"]`, the class of `Class["key"]`, the member written
        // of a table.
        let container = match entry.is_table() {
            true => member_text(&w.class_qualname, &w.attr, None),
            false => split_item(&entry.text)?.0.to_owned(),
        };
        (!allowed).then_some((container, (key, position)))
    }

    /// Whether the boundary checks writes (`forbid-writes`).
    fn checks_writes(&self) -> bool {
        !self.forbid_writes.is_empty()
    }

    /// Whether the boundary checks reads (`forbid-reads`).
    fn checks_reads(&self) -> bool {
        !self.forbid_reads.is_empty()
    }

    /// What the class family of the glob entry at `place` has of the member `attr` from project
    /// code ([`BoundaryContract::glob_names`]). An entry with no such names writes its member out,
    /// so an access of the name is one of it, as [`ContractTarget::matches_on_unknown`] takes it.
    fn membership(&self, place: EntryPlace, attr: &str) -> Membership {
        (self.glob_names.get(&place)).map_or(Membership::Has, |names| names.membership(attr))
    }

    /// The read entries a read of `attr` on an object of unknown class may be one of: a glob
    /// names only the names its class family has from project code
    /// ([`ContractTarget::matches_on_unknown`]).
    fn reads_on_unknown(&self, attr: &str) -> Vec<&ContractTarget> {
        (self.read_entries())
            .filter(|&(place, t)| {
                t.matches_on_unknown(attr, || self.membership(place, attr)) == Membership::Has
            })
            .map(|(_, t)| t)
            .collect()
    }

    /// The write entries a write heki cannot tie to a class may write
    /// ([`ContractTarget::may_write_unresolved`]): on an object of unknown class, a glob names
    /// only the names its class family has from project code.
    fn writes_unresolved(
        &self,
        cx: &CheckContext<'_>,
        w: &UnresolvedWriteSite,
    ) -> Vec<&ContractTarget> {
        (self.write_entries())
            .filter(|&(at, t)| {
                let mut functions = self.functions.borrow_mut();
                let function = || *(functions.entry(at)).or_insert_with(|| t.may_hold_function(cx));
                t.may_write_unresolved(w, |attr| self.membership(at, attr), function)
            })
            .map(|(_, t)| t)
            .collect()
    }

    /// Whether the allowances of `list` allow an access heki cannot tie to a class, of the member
    /// `attr` (`None`: a name computed at run time), that may be one of `entries`: on an object
    /// of a known `holder` (a class, or a module's namespace), that holder; on an object of
    /// unknown class (`None`), every class of each entry's family. Whatever class the object is,
    /// the access is then no forbidden one. An entry naming no project class is never covered.
    /// The allowances covering it are marked.
    fn allows_unresolved<'t>(
        &self,
        list: AllowList,
        entries: impl Iterator<Item = &'t ContractTarget>,
        holder: Option<MemberHolder<'_>>,
        attr: Option<&str>,
    ) -> bool {
        let (allowances, marks) = match list {
            AllowList::Writes => (&self.allowances.allow_writes, &self.marks.writes),
            AllowList::Reads => (&self.allowances.allow_reads, &self.marks.reads),
        };
        if allowances.is_empty() {
            return false;
        }
        let allowed = |h: MemberHolder<'_>| allowances.iter().any(|a| a.allows_member(h, attr));
        let mark = |h: MemberHolder<'_>| {
            let allowing =
                (allowances.iter().enumerate()).filter(|(_, a)| a.allows_member(h, attr));
            allowing.for_each(|(position, _)| marks.set(position));
        };
        if let Some(holder) = holder {
            let allows = allowed(holder);
            if allows {
                mark(holder);
            }
            return allows;
        }
        let entries: Vec<&ContractTarget> = entries.collect();
        let allows = {
            let mut covered = self.covered.borrow_mut();
            entries.iter().all(|t| {
                let key = (list, t.text.clone(), attr.map(str::to_owned));
                *covered.entry(key).or_insert_with(|| {
                    !t.classes.is_empty()
                        && t.classes.iter().all(|c| allowed(MemberHolder::Class(c)))
                })
            })
        };
        if allows && marks.is_on() {
            let mut allowing = self.allowing.borrow_mut();
            for t in &entries {
                let key = (list, t.text.clone(), attr.map(str::to_owned));
                let positions = allowing.entry(key).or_insert_with(|| {
                    let steps = &self.allowing_steps;
                    (allowances.iter().enumerate())
                        .filter(|(_, a)| a.allows_member_of_some(&t.classes, attr, steps))
                        .map(|(position, _)| position)
                        .collect()
                });
                positions.iter().for_each(|&position| marks.set(position));
            }
        }
        allows
    }

    /// What the boundary forbids the read of `name`, a module attribute outside the project, as:
    /// the [`forbidden_text`] of the first `forbid-reads` entry naming it, with that entry.
    /// Nothing when an `allow-reads` entry names it, which then counts as used. An entry
    /// `M.*` names the attributes of `M`, not the module `M` read to reach one (`sys` of
    /// `sys.platform`, `import sys`, or `email.parser` for `email.parse?.*`).
    fn forbidden_external_read(&self, name: &str) -> Option<(String, EntryPlace)> {
        let naming = self.external_reads.naming_external(name);
        let holds = |k: usize| {
            self.read_holders[k]
                .as_ref()
                .is_some_and(|m| m.is_match(name))
        };
        let &position = naming.iter().find(|&&k| !holds(k))?;
        let allowing = (self.allowances.external_allow_reads.iter().enumerate())
            .filter(|(_, a)| a.names_external(name))
            .map(|(k, _)| k)
            .collect::<Vec<_>>();
        if !allowing.is_empty() {
            allowing.into_iter().for_each(|k| self.marks.reads.set(k));
            return None;
        }
        let entry = &self.forbid_reads[position].text;
        let text = if has_glob_syntax(entry) {
            name.to_owned()
        } else {
            entry.clone()
        };
        Some((text, ("forbid-reads", position)))
    }

    /// The place in `forbid` of `token`, if the boundary forbids it.
    fn token_place(&self, token: CatalogToken) -> Option<usize> {
        self.catalog_tokens.get(&token).copied()
    }

    /// The token forbidding `access` as a read of the environment, if one does, and how it reads
    /// ([`reads_environment`]): `import-probes` the import probes, `reads-environment` the other
    /// reads, and, where the boundary does not forbid those, `reads-environment-variables` the
    /// reads of the environment variables. The report of the access names this token.
    fn forbids_environment(
        &self,
        cx: &CheckContext<'_>,
        access: &ExternalAccess,
    ) -> Option<(CatalogToken, EnvironmentUse)> {
        let reads = self.token_place(CatalogToken::ReadsEnvironment).is_some();
        let variables = self
            .token_place(CatalogToken::ReadsEnvironmentVariables)
            .is_some();
        let probes = self.token_place(CatalogToken::ImportProbes).is_some();
        if !(reads || variables || probes) {
            return None;
        }
        let how = reads_environment(cx.kb, access, probes)?;
        let token = match how {
            EnvironmentUse::ImportProbe => CatalogToken::ImportProbes,
            _ if reads => CatalogToken::ReadsEnvironment,
            _ if variables
                && (cx.kb.lookup(&access.name))
                    .is_some_and(EcosystemEntry::reads_environment_variables) =>
            {
                CatalogToken::ReadsEnvironmentVariables
            }
            _ => return None,
        };
        Some((token, how))
    }

    /// How `writes-environment-variables` forbids `access`, if it does: a call of a function the
    /// ecosystem catalog tags as one changing the environment variables (`os.putenv`), or a
    /// change of an entry of a mapping it tags (`os.environ`). Binding another mapping to the
    /// name (`os.environ = {}`, `mock.patch("os.environ", {})`) changes no variable.
    fn forbids_environment_write(
        &self,
        cx: &CheckContext<'_>,
        access: &ExternalAccess,
    ) -> Option<(CatalogToken, EnvironmentUse)> {
        let token = CatalogToken::WritesEnvironmentVariables;
        self.token_place(token)?;
        let tagged = |write| {
            cx.kb
                .lookup(&access.name)
                .and_then(EcosystemEntry::environment_write)
                == Some(write)
        };
        let how = match access.kind {
            AccessKind::Call => tagged(EnvironmentWrite::Call).then_some(EnvironmentUse::Call),
            AccessKind::Write(kind) => (!kind.rebinds() && tagged(EnvironmentWrite::Items))
                .then_some(EnvironmentUse::Write),
            AccessKind::Read
            | AccessKind::ImportProbe
            | AccessKind::NamespaceRead(_)
            | AccessKind::OwnGlobalRead
            | AccessKind::NamespaceWrite(_)
            | AccessKind::ModuleRead(_) => None,
        };
        Some((token, how?))
    }

    /// How `nondeterminism` forbids `access`, if it does: a call of a function the ecosystem
    /// catalog tags as giving the time of the call or a random value.
    fn forbids_nondeterminism(
        &self,
        cx: &CheckContext<'_>,
        access: &ExternalAccess,
    ) -> Option<(CatalogToken, EnvironmentUse)> {
        let token = CatalogToken::Nondeterminism;
        self.token_place(token)?;
        if access.kind != AccessKind::Call {
            return None;
        }
        let how = match cx.kb.lookup(&access.name)?.nondeterminism()? {
            Nondeterminism::Clock => EnvironmentUse::Clock,
            Nondeterminism::Random => EnvironmentUse::Random,
        };
        Some((token, how))
    }
}

/// An allowance list, an entry's text, and a member (`None`: any member) of
/// [`Boundary::covered`] and [`Boundary::allowing`].
type CoverKey = (AllowList, String, Option<String>);

/// An entry of a boundary by its list and its place there ([`BoundaryContract::read_entries`],
/// [`BoundaryContract::write_entries`]).
type EntryPlace = (&'static str, usize);

/// The allowances of a boundary ([`Boundary::allows_unresolved`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AllowList {
    Writes,
    Reads,
}

/// How `access` reads the environment, as a boundary forbidding `reads-environment` forbids it:
/// a call or a read the ecosystem catalog tags as one of the environment, an import of a module
/// not established to be the project's, or, with `import_probes` (the `import-probes` token), an
/// import probe.
pub(crate) fn reads_environment(
    kb: &EffectiveEcosystemKb,
    access: &ExternalAccess,
    import_probes: bool,
) -> Option<EnvironmentUse> {
    let tagged = |kind| {
        kb.lookup(&access.name)
            .and_then(EcosystemEntry::environment_access)
            == Some(kind)
    };
    match access.kind {
        AccessKind::Call => (tagged(EnvironmentAccess::Call)
            || tagged(EnvironmentAccess::Import) && !access.imports_project_module)
            .then_some(EnvironmentUse::Call),
        AccessKind::Read => tagged(EnvironmentAccess::Read).then_some(EnvironmentUse::Read),
        AccessKind::ImportProbe => import_probes.then_some(EnvironmentUse::ImportProbe),
        // The catalog tags no write, and a project module's names are no environment.
        AccessKind::Write(_)
        | AccessKind::NamespaceRead(_)
        | AccessKind::OwnGlobalRead
        | AccessKind::NamespaceWrite(_)
        | AccessKind::ModuleRead(_) => None,
    }
}

/// What a forbidden access of a [`CatalogToken`] does, as the report says it.
#[derive(Clone, Copy)]
pub(crate) enum EnvironmentUse {
    Call,
    Read,
    ImportProbe,
    /// Changes an entry of the mapping.
    Write,
    /// A call reading the clock.
    Clock,
    /// A call drawing a random value.
    Random,
}

/// `effect boundary `name``.
fn boundary_label(name: &str) -> String {
    format!("effect boundary {}", heki_env::contract_label(name))
}

/// The project's resolved call edges: what the bare searches of `unused-allowances` are
/// budgeted by.
fn project_call_edges(cx: &CheckContext<'_>) -> usize {
    let sites = cx.index.files.values().flat_map(|file| &file.call_sites);
    sites.map(|site| site.project_callees().len()).sum()
}

/// What the calls in every module pass besides lambdas to the parameter the passed-to table
/// `to` names, from each file ([`heki_effect::FileSummary::passed_functions`]).
pub(crate) fn passed_functions<'i>(
    cx: &CheckContext<'i>,
    to: &PassedTo,
) -> Vec<&'i heki_effect::PassedFunctions> {
    let callee = cx.decls.canonical(&to.passed_to);
    let entry = heki_effect::lambdas::passed_entry(&callee, &to.parameter);
    (cx.index.files.values())
        .filter_map(|f| f.passed_functions(&entry))
        .collect()
}

fn parse_boundaries(cx: &CheckContext<'_>) -> Result<Vec<ParsedBoundary>, RuleConfigError> {
    let all_classes = project_classes(cx);
    let members = std::sync::OnceLock::new();
    // Each contract is parsed on its own, on every thread: they are parsed before any check
    // records what it reads ([`prepare_boundaries`]). The first bad one in the order of the
    // configuration is the one reported.
    let configured: Vec<_> = cx.config.effect_boundaries.iter().enumerate().collect();
    let parse = |&(index, b): &(usize, &EffectBoundaryRule)| {
        let effects = forbidden_effects(b)?;
        let position = |token: &str| b.forbid.iter().position(|t| t == token);
        if !b.allow_writes.is_empty() && b.forbid_writes.is_empty() {
            return Err(RuleConfigError::AllowWritesWithoutForbid(b.name.clone()));
        }
        if !b.allow_reads.is_empty() && b.forbid_reads.is_empty() {
            return Err(RuleConfigError::AllowReadsWithoutForbid(b.name.clone()));
        }
        let external_reads = (b.forbid_reads.iter())
            .map(|t| {
                FunctionMatcher::outside_names(
                    cx.kb,
                    read_name(t),
                    "effect-boundaries.forbid-reads",
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let external_reads =
            FunctionMatchers::new(external_reads, "effect-boundaries.forbid-reads")?;
        let read_holders = (b.forbid_reads.iter())
            .map(|t| {
                let holder = t.pattern().and_then(|t| Some((t.strip_suffix(".*")?, t)));
                holder
                    .map(|(h, t)| NamePart::new(h, t, "effect-boundaries.forbid-reads"))
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        let targets = |entries: &[AttributeEntry], context: &'static str| {
            parse_targets(cx, &all_classes, entries, context, context)
        };
        let overrides = Overrides::Project(cx);
        let (passed_to, _) = split_scopes(&b.scopes);
        // Parsed in the order of the keys, so the first bad entry is the one reported.
        let scopes = BoundaryScopes {
            passed: (passed_to.iter())
                .flat_map(|to| passed_functions(cx, to))
                .flat_map(|passed| passed.functions.iter())
                .collect(),
            ..BoundaryScopes::of(b, overrides)?
        };
        let forbid_writes = targets(&b.forbid_writes, "effect-boundaries.forbid-writes")?;
        let allow_writes = targets(&b.allow_writes, "effect-boundaries.allow-writes")?;
        let read_targets = |entries: &[AttributeEntry], context: &'static str| {
            parse_read_targets(cx, &all_classes, entries, context, context)
        };
        let forbid_reads = read_targets(&b.forbid_reads, "effect-boundaries.forbid-reads")?;
        let allow_reads = read_targets(&b.allow_reads, "effect-boundaries.allow-reads")?;
        let external_allow_reads = (b.allow_reads.iter())
            .map(|t| {
                FunctionMatcher::outside_names(cx.kb, read_name(t), "effect-boundaries.allow-reads")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let call_texts: Vec<CallTargetText> = (b.forbid_calls.iter())
            .map(|t| CallTargetText::pattern(t))
            .collect();
        let forbid_calls = parse_call_targets(
            cx,
            &all_classes,
            &call_texts,
            "effect-boundaries.forbid-calls",
            Subclasses::Covered,
        )?;
        let references = counts_references(b.references.as_deref());
        let context = "effect-boundaries.allow-calls";
        let allow_calls = (scope_entries(&b.allow_calls, context, overrides)?.into_iter())
            .zip(&b.allow_calls)
            .map(|(matcher, entry)| matcher.with_other_names(cx.kb, entry.text(), context))
            .collect::<Result<Vec<_>, _>>()?;
        let mut contract = BoundaryContract {
            index,
            name: b.name.clone(),
            label: boundary_label(&b.name),
            scopes,
            passed_to: passed_to.into_iter().cloned().collect(),
            effects,
            mutates_params: position("mutates-params"),
            forbid_writes,
            forbid_reads,
            external_reads,
            read_holders,
            calls: !b.forbid_calls.is_empty(),
            forbid_calls,
            references,
            note: b.message.clone(),
            allow_fresh: allows_fresh(b.fresh_objects.as_deref()),
            catalog_tokens: (CatalogToken::ALL.into_iter())
                .filter_map(|t| Some((t, position(t.name())?)))
                .collect(),
            report_unresolved: reports_unresolved(b.unresolved.as_deref()),
            glob_names: BTreeMap::new(),
        };
        // Accesses on a helper's parameter are judged through the classes its callers pass
        // under every `unresolved` setting, and they ask which names a glob may name.
        let members = members.get_or_init(|| ClassMembers::new(cx.index));
        contract.glob_names = contract.glob_names_of(members, cx.decls);
        Ok(ParsedBoundary {
            contract: Arc::new(contract),
            allowances: Arc::new(BoundaryAllowances {
                allow_writes,
                allow_reads,
                external_allow_reads,
                allow_calls,
            }),
        })
    };
    let parsed = par::each(&configured, parse);
    parsed.into_iter().collect()
}

/// The `effect-boundaries` contracts, parsed once per state of the index and the declarations
/// ([`crate::ProjectShared`]): their targets and scopes name project classes and functions.
fn parsed_boundaries<'a>(cx: &CheckContext<'a>) -> &'a ParsedBoundaries {
    (cx.shared_tables().boundaries).get_or_init(|| parse_boundaries(cx).map(Into::into))
}

/// Whether the check runs `EFF201`, which takes the parsed `effect-boundaries` contracts.
pub(crate) fn judges_effect_boundaries(config: &HekiConfig, selection: &RuleSelection) -> bool {
    selection.is_enabled("EFF201") && !config.effect_boundaries.is_empty()
}

/// The modules whose check can fail on a configuration setting where the check over no file
/// passes: the modules passing the lambdas a `lambda-parameters` table types, whose classes must
/// name a class there ([`lambda_parameter_classes`]). A run that checks only some files (the
/// language server) checks these too, to fail on the settings as `heki check` does.
pub fn modules_checked_against_options(
    config: &HekiConfig,
    index: &heki_effect::ProjectIndex,
    decls: &ProjectDecls,
) -> BTreeSet<String> {
    let entries = typed_entries(config, decls);
    (index.files.values())
        .filter(|f| entries.iter().any(|(e, _)| f.passes_lambdas_to(e)))
        .map(|f| f.module_name.clone())
        .collect()
}

/// The parameters the `lambda-parameters` tables type the lambdas passed to, as
/// [`heki_effect::lambdas::passed_entry`] writes them, each with its table.
fn typed_entries<'c>(
    config: &'c HekiConfig,
    decls: &ProjectDecls,
) -> Vec<(String, &'c heki_env::LambdaParameters)> {
    (config.lambda_parameters.iter())
        .map(|t| {
            let callee = decls.canonical(&t.passed_to);
            (heki_effect::lambdas::passed_entry(&callee, &t.parameter), t)
        })
        .collect()
}

/// Each class of a `lambda-parameters` table names a class in the module of the lambdas the
/// table types, of each checked module passing one: else the first that names none is the
/// error. A check of one file fails here alone: [`modules_checked_against_options`] names the
/// modules it can fail in.
pub(crate) fn lambda_parameter_classes(cx: &CheckContext<'_>) -> Result<(), RuleConfigError> {
    let entries = typed_entries(cx.config, cx.decls);
    if entries.is_empty() {
        return Ok(());
    }
    for file in (cx.units.iter()).filter_map(|u| cx.index.files.get(&u.input.path)) {
        let decls = cx.index.module_decls(&file.module_name);
        for (_, table) in entries.iter().filter(|(e, _)| file.passes_lambdas_to(e)) {
            let names_no_class = |class: &&String| {
                !heki_effect::lambdas::leaves_parameter(class)
                    && decls.as_deref().is_none_or(|m| {
                        heki_effect::lambdas::parameter_classes(cx.decls, m, class).is_empty()
                    })
            };
            if let Some(class) = table.classes.iter().find(names_no_class) {
                return Err(RuleConfigError::LambdaTypeNamesNoClass {
                    passed_to: table.passed_to.clone(),
                    parameter: table.parameter.clone(),
                    class: class.clone(),
                    module: file.module_name.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Parse the `effect-boundaries` contracts before the rules run when `EFF201` will take them
/// ([`crate::ProjectShared`]): no check then reads what parsing them reads.
pub(crate) fn prepare_boundaries(cx: &CheckContext<'_>) {
    if judges_effect_boundaries(cx.config, cx.selection) {
        parsed_boundaries(cx);
    }
}

/// The boundaries of one check: each parsed contract with the tables and the budget of the
/// check's searches. `call_edges` keeps the number of the project's call edges for every copy.
fn boundaries<'a>(
    cx: &CheckContext<'a>,
    call_edges: &OnceLock<usize>,
) -> Result<Vec<Boundary>, RuleConfigError> {
    let parsed = parsed_boundaries(cx).clone()?;
    let scopes_held = Rc::new(ScopeIndex::new(
        (parsed.iter()).map(|p| Arc::clone(&p.contract)).collect(),
    ));
    let boundary = |(place, p): (usize, &ParsedBoundary)| {
        let held = || (Rc::clone(&scopes_held), place);
        let marks = EffectMarks::of(cx.allowance_uses, p.contract.index);
        let bare = (marks.is_on()).then(|| {
            let budget = Budget::of_graph(
                "effect_boundaries_unused_allowances",
                *call_edges.get_or_init(|| project_call_edges(cx)),
            );
            Box::new(Boundary {
                search_budget: Some(budget),
                ..Boundary::new(Arc::clone(&p.contract), held())
            })
        });
        Boundary {
            allowances: Arc::clone(&p.allowances),
            marks,
            bare,
            ..Boundary::new(Arc::clone(&p.contract), held())
        }
    };
    Ok(parsed.iter().enumerate().map(boundary).collect())
}

/// `EFF201`: functions of `effect-boundaries` scopes must not reach a forbidden effect,
/// directly or through calls. Each scope function is searched breadth first over the IR-free
/// call graph (so every chain is a shortest one), without entering `allow-calls`, other
/// scope functions (they report for themselves), or `async def` bodies that do not run at the
/// call.
pub(crate) fn eff201(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_effect_boundaries(cx.config, cx.selection) {
        return Ok(());
    }
    let call_edges = OnceLock::new();
    let boundaries = boundaries(cx, &call_edges)?;
    let sites = cx.sites_by_caller();
    let references = if boundaries.iter().any(|b| b.calls) {
        cx.reference_sites_by_caller()
    } else {
        Cow::default()
    };
    let selects_lambdas = boundaries.iter().any(|b| !b.passed_to.is_empty());
    // Each unit is searched on its own, with its own copy of the boundaries' tables, and the
    // searches of the bare contracts (`unused-allowances`), which share a budget per boundary,
    // run after, in the order of the units and their functions.
    let sites_pair = (&*sites, &*references);
    let searched: Vec<Result<UnitSearches, RuleConfigError>> = if cx.decls.recording() {
        let search = |unit| search_unit(cx, &boundaries, sites_pair, selects_lambdas, unit);
        cx.units.iter().map(search).collect()
    } else {
        let own = || self::boundaries(cx, &call_edges).expect("parsed for the check");
        par::each_with(cx.units, own, |own, unit| {
            search_unit(cx, own, sites_pair, selects_lambdas, unit)
        })
    };
    for (searched, unit) in searched.into_iter().zip(cx.units) {
        let _judging = crate::allowance_uses::Judging::file(&unit.input.path);
        let unit = searched?;
        out.extend(unit.reports);
        for Later { place, refused } in unit.later {
            boundaries[place].judge_refused(cx, sites_pair, &refused);
        }
    }
    Ok(())
}

/// What searching one unit's scope functions found: its reports, and the judgments of the bare
/// contracts its searches leave for the check to make in order.
#[derive(Default)]
struct UnitSearches {
    reports: Vec<Diagnostic>,
    later: Vec<Later>,
}

/// A judgment of a bare contract ([`Boundary::judge_refused`]) of the boundary at `place`.
struct Later {
    place: usize,
    refused: Vec<Refused>,
}

/// Search the scope functions of `unit` for [`eff201`] with `boundaries`.
fn search_unit<'c>(
    cx: &CheckContext<'c>,
    boundaries: &[Boundary],
    (sites, references): (&SitesByCaller<'_>, &SitesByCaller<'_>),
    selects_lambdas: bool,
    unit: &ModuleUnit<'_>,
) -> Result<UnitSearches, RuleConfigError> {
    let _judging = crate::allowance_uses::Judging::file(&unit.input.path);
    let mut judged = UnitSearches::default();
    // By key, whether a class body, and boundary: a class and a function may share a name, each
    // defined in one branch of an `if`.
    let mut done: FxHashSet<(FuncKey, bool, usize)> = FxHashSet::default();
    let module = LazyCell::new(|| ModuleCode::of_unit(cx, unit, (sites, references)));
    for f in &unit.input.ir.functions {
        let key = CheckContext::key(unit, f);
        // The code of a class statement the module body runs is the class's, a scope searched
        // from the module body ([`RootCode`]).
        let start = if f.is_class_body {
            FuncKey {
                module: key.module.clone(),
                qualname: "<module>".to_owned(),
            }
        } else {
            key.clone()
        };
        // A function two files define (a `.pyi` stub beside its `.py`) is searched in the file
        // the index links it to, whose code its reach is: the other file has none of it.
        if (cx.index.file_of(&start)).is_some_and(|path| path != unit.input.path) {
            continue;
        }
        let root = LazyCell::new(|| {
            if !(f.is_class_body || f.is_module_body) {
                return Some(RootCode::Whole);
            }
            match (*module).as_ref() {
                Some(m) => (m.owners.by_key.get(&key)).map(|&owner| RootCode::Owner(owner)),
                None => (!f.is_class_body).then_some(RootCode::Whole),
            }
        });
        for (bi, b) in boundaries.iter().enumerate() {
            if !b.in_scope(&key) {
                continue;
            }
            // A class made per call is the code of the function making it.
            let Some(root) = root.as_ref() else {
                break;
            };
            if done.insert((key.clone(), f.is_class_body, bi)) {
                let module = matches!(root, RootCode::Owner(_)).then(|| (*module).as_ref());
                let root = (root.clone(), module.flatten());
                let reach = Reach::search(cx, (sites, references), b, (&start, f.span), root);
                reach.report(cx, b, unit, f, &key, &mut judged.reports);
                judged.later.push(Later {
                    place: bi,
                    refused: reach.into_refused(b, f.params.len()),
                });
            }
        }
    }
    if !selects_lambdas {
        return Ok(judged);
    }
    let tables = boundaries.iter().flat_map(|b| &b.passed_to);
    let callees = heki_effect::lambdas::passed_callees(cx.decls, tables);
    let typed = TypeCtx::new(&unit.input, cx.decls, cx.kb);
    let lambdas = heki_effect::lambdas::passed_lambdas(&typed, &callees);
    for (bi, b) in boundaries.iter().enumerate() {
        // The selected lambdas by key, with the first one's definition: a key a scope
        // naming a function selects whole is searched whole.
        let mut selected: BTreeMap<FuncKey, (&IrFunction, Vec<Span>)> = BTreeMap::new();
        for lambda in &lambdas {
            if !(b.passed_to.iter()).any(|to| lambda.selected_by(to, cx.decls)) {
                continue;
            }
            let f = unit.input.ir.function(lambda.func);
            let key = CheckContext::key(unit, f);
            if done.contains(&(key.clone(), false, bi)) || b.scopes.leaves_out(&key) {
                continue;
            }
            (selected.entry(key).or_insert_with(|| (f, Vec::new())).1).push(lambda.span);
        }
        for (key, (f, spans)) in selected {
            let start = (&key, f.span);
            let root = (RootCode::Lambdas(spans), None);
            let reach = Reach::search(cx, (sites, references), b, start, root);
            reach.report(cx, b, unit, f, &key, &mut judged.reports);
            judged.later.push(Later {
                place: bi,
                refused: reach.into_refused(b, f.params.len()),
            });
        }
    }
    Ok(judged)
}

/// Whether every local write of this helper's parameter, class and attribute is
/// judged as an entry. Any other change still needs the caller's indirect write.
type EntryWrites = FxHashMap<(FuncKey, usize, String, String), bool>;

/// Whether the helper call among the call sites `own` changes the field the write `w`
/// names outside the callees `b` refuses ([`helper_changes_field`]). With `past`, the callees
/// the contract there refuses while `b` counts them go to its list.
fn changes_through_helper(
    cx: &CheckContext<'_>,
    (sites, own): (&SitesByCaller<'_>, &[(&Path, &CallSite)]),
    w: &TypedFieldWriteSite,
    b: &Boundary,
    entries: &EntryWrites,
    past: Option<(&Boundary, &RefCell<Vec<FuncKey>>)>,
) -> bool {
    let count_attr = |func: &FuncKey, param, attr: &str| {
        entries.is_empty()
            || entries.get(&(
                func.clone(),
                param,
                w.class_qualname.clone(),
                attr.to_owned(),
            )) != Some(&true)
    };
    // A generator iterated by a project function has two lead hops at the same site.
    // A write propagated from another call may also have two hops. Its delivery differs.
    let chain = &w.via_chain;
    let hop = chain.last().expect("an indirect write has a helper hop");
    own.iter().any(|(_, site)| {
        site.span == hop.span
            && site.project_callees().iter().any(|bc| {
                bc.callee.fqn() == hop.callee
                    && b.counts_past(cx, site, &bc.callee, past)
                        .is_some_and(|d| match d.via {
                            Some(via) => chain.len() == 2 && *via == hop.caller,
                            None => chain.len() == 1,
                        })
                    && helper_changes_field(cx, sites, bc, w, count_attr, |site, callee| {
                        b.counts_past(cx, site, callee, past)
                    })
            })
    })
}

/// What the parameters of a node's function hold of the parameters of the search's start, by
/// parameter: the start parameters it holds or holds an object of (any change counts), and those
/// it holds a shallow copy of (only a change below the copy's top level counts), as bits.
type ParamHolds = JoinMap<usize, (Or, Or)>;

/// What the parameters of node `i`'s function hold of start parameter `p` ([`ParamHolds`]).
fn holds_of(found: &[Option<ParamHolds>], i: usize, p: u8) -> (u64, u64) {
    let bits = (found.get(i).and_then(Option::as_ref)).and_then(|h| h.get(&usize::from(p)));
    bits.map_or((0, 0), |(full, below)| (full.0, below.0))
}

/// Join into `held` what the call binding `bc` hands each parameter of the callee, when what
/// the caller's parameter `p` holds is `of(p)` ([`ParamHolds`]).
fn hand_params(bc: &BoundCallee, of: impl Fn(u8) -> (u64, u64), held: &mut ParamHolds) {
    for (k, o) in bc.params.iter().enumerate() {
        // The parameter itself keeps what counts. A part of it, or of a copy of it, is below the
        // top level.
        let mut bits = (0, 0);
        if let Some((p, part)) = &o.param {
            let (full, below) = of(*p);
            bits.0 |= full;
            if part.is_some() {
                bits.0 |= below;
            } else {
                bits.1 |= below;
            }
        }
        for (p, _) in &o.rare().param_elements {
            let (full, below) = of(*p);
            bits.0 |= full | below;
        }
        // A copy of it, or of a part of it, shares only what is below its own top level.
        if let Some((p, _)) = &o.rare().param_copy {
            let (full, below) = of(*p);
            bits.1 |= full | below;
        }
        if bits != (0, 0) {
            held.insert(k, (Or(bits.0), Or(bits.1)));
        }
    }
}

/// A project callee the search does not follow because the allowances refuse it, while the
/// bare contract would follow it (`unused-allowances`): the node the bare search starts from,
/// the call reaching it, and the functions an entry may name to refuse it
/// ([`Boundary::counts`]: the callee when its body runs, the function iterating its result).
struct Refused {
    node: ReachNode,
    span: Span,
    refusing: Vec<FuncKey>,
    /// With `mutates-params`, what the callee's parameters hold of the scope function's at the
    /// call, by parameter: the scope parameters it holds an object of, and those it holds a
    /// shallow copy of ([`Reach::into_refused`]).
    passed: Vec<(usize, (u64, u64))>,
}

/// What a search with the bare contract of `unused-allowances` finds from a node.
#[derive(Debug, Clone, Copy)]
struct BareFound {
    /// Anything [`Reach::report`] reports but a change of a parameter, or what a search cut short
    /// by its budget cannot tell.
    other: bool,
    /// With `mutates-params`, the parameters of the node's function whose objects the reached
    /// functions change: when each holds an object, and when each holds a shallow copy of one
    /// (only a change below its top level counts) ([`Reach::param_holds`]).
    changes: (u64, u64),
}

impl BareFound {
    /// What a search past the budget answers: anything.
    const ANYTHING: Self = Self {
        other: true,
        changes: (0, 0),
    };

    /// Whether it found anything for the scope function whose parameters the node's function's
    /// hold as `passed` says ([`Refused::passed`]).
    fn through(self, passed: &[(usize, (u64, u64))]) -> bool {
        let changes = |mask: u64, k: usize| k < 64 && mask & (1u64 << k) != 0;
        self.other
            || (passed.iter()).any(|&(k, (held, copied))| {
                held != 0 && changes(self.changes.0, k) || copied != 0 && changes(self.changes.1, k)
            })
    }
}

/// Reached nodes in breadth-first order (`0`: the scope function's body): a function, which of
/// its facts, and the parent node with the hops from it.
type Nodes = Vec<(FuncKey, Facts, Option<(usize, Vec<CallHop>)>)>;

/// The parameter classes on a route through helpers that call members of their parameters.
/// Keep the class and whether a construction rules out subclass overrides.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Receivers(BTreeMap<u8, (Arc<str>, bool)>);

impl Receivers {
    /// The classes `bc` binds to the parameters its callee calls members of: the instances the
    /// call constructs, and the classes of this node's parameters it hands on. Each callee
    /// calling members takes their count of `budget`: past it, the search binds no more classes.
    fn passed(&self, cx: &CheckContext<'_>, bc: &BoundCallee, budget: &Budget) -> Self {
        let mut passed = Self::default();
        let carries_class = |origin: &heki_effect::ArgOrigin| {
            origin.typed_instance.is_some()
                || matches!(origin.param, Some((q, None)) if self.0.contains_key(&q))
        };
        if !bc.params.iter().any(carries_class) {
            return passed;
        }
        let members = cx
            .decls
            .function_decl(&bc.callee)
            .and_then(|d| d.calls_members.as_deref());
        if let Some(members) = members
            && budget.take(members.len())
        {
            let bound = |p: u8| bc.params.get(usize::from(p)).map(|origin| (p, origin));
            for (p, origin) in members.iter().filter_map(|m| bound(m.param)) {
                if let Some(class) = &origin.typed_instance {
                    passed
                        .0
                        .insert(p, (Arc::from(class.as_str()), origin.exact));
                } else if let Some((q, None)) = origin.param
                    && let Some(receiver) = self.0.get(&q)
                {
                    passed.0.insert(p, receiver.clone());
                }
            }
        }
        passed
    }
}

type ReachNode = (FuncKey, Facts, Place, Receivers);

/// What a search keeps of each node for [`Reach::keep_quiet`].
#[derive(Default)]
struct NodeFacts {
    /// Whether its steps or the judgments at it made a fact ([`facts_made`]), followed a call
    /// binding one object to several parameters, or judged a write by what the calls into it
    /// pass ([`Self::reads_inflow`]).
    made: Vec<bool>,
    /// What its steps took of `receiver_steps`, or, skipped, the most its closure takes.
    taken: Vec<usize>,
    skipped: Vec<bool>,
}

impl NodeFacts {
    fn expand(&mut self, made: bool, taken: usize) {
        self.made.push(made);
        self.taken.push(taken);
        self.skipped.push(false);
    }

    fn skip(&mut self, most: usize) {
        self.made.push(false);
        self.taken.push(most);
        self.skipped.push(true);
    }

    /// Note whether judging node `i` made a fact since the count was `before`.
    fn judged(&mut self, i: usize, before: u64) {
        self.made[i] |= facts_made() != before;
    }

    /// Note that a judgment at node `i` reads what the followed calls into it pass, which the
    /// state of node `i` does not decide.
    fn reads_inflow(&mut self, i: usize) {
        self.made[i] = true;
    }
}

/// The most of `receiver_steps` the states of a closure take together ([`Reach::keep_quiet`]): a
/// state the closure reaches on two ways counts twice, which keeps it a bound.
#[derive(Clone, Default, PartialEq)]
struct ClosureSteps(usize);

impl walk::Join for ClosureSteps {
    fn join(&mut self, other: &Self) -> bool {
        self.0 = self.0.saturating_add(other.0);
        other.0 != 0
    }
}

/// The local facts of `func`, when a node of `facts` runs its body.
fn body_locals<'c>(
    cx: &CheckContext<'c>,
    func: &FuncKey,
    facts: Facts,
) -> Option<&'c EffectSummary> {
    let path = cx.index.file_of(func)?;
    (cx.index.files[path].local_functions.get(func))
        .map(Arc::as_ref)
        .filter(|s| facts == s.body_facts())
}

/// The nodes of each function, kind of facts, and whether it runs in another process
/// ([`Reach::node`]): the one binding no initializer's `self`, and the one binding some.
#[derive(Default)]
struct NodeIndex {
    plain: FxHashMap<ReachNode, usize>,
    initializing: FxHashMap<ReachNode, usize>,
}

/// Where a node of the search runs relative to the thread of the scope the search starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    /// The scope's own thread (the search's start, and what it calls there).
    Caller,
    /// Below a worker thread: what it writes and reads counts, but its blocking calls make the
    /// worker wait, not the scope (`CallSite::hides`).
    Thread,
    /// Below a worker given copies of the arguments (`CallSite::passes_copies`): as `Thread`, and
    /// what it changes stays there, as summary propagation leaves such a worker's changes out
    /// of its caller's facts.
    Process,
}

impl Place {
    /// Where the callees of `site` run when the caller runs here.
    fn below(self, site: &CallSite) -> Self {
        if self == Self::Process || site.passes_copies() {
            Self::Process
        } else if self == Self::Thread || site.runner == Runner::Worker {
            Self::Thread
        } else {
            Self::Caller
        }
    }

    /// Whether the blocking effect `e` of a call made here does not block the scope's thread.
    fn hides(self, e: ExecEffectKind) -> bool {
        self != Self::Caller && e.blocks()
    }
}

/// The parameters of `bc`'s callee bound to an object the caller's parameters `held` may be,
/// with the initializer whose `self` they hold (`(initializer node, held)`,
/// [`Reach::initialized_by`]). The objects are mapped across the call as the summaries map a
/// helper's writes to its caller (`caller_params_of`), so an initializer initializes its `self`
/// through every helper it passes it to.
fn initializing_at((init, held): (usize, u64), bc: &BoundCallee) -> Option<(usize, u64)> {
    let bound = (0..bc.params.len().min(64))
        .filter(|&k| bc.caller_params_of(1u64 << k) & held != 0)
        .fold(0, |mask, k| mask | 1u64 << k);
    (bound != 0).then_some((init, bound))
}

/// The hops of a call at `span` of `caller` (in `path`) to `callee`: through `via` first when
/// the callee's facts run inside the function iterating its result.
fn call_hops(
    caller: &FuncKey,
    (path, span): (&Path, Span),
    via: Option<&FuncKey>,
    callee: &FuncKey,
) -> Vec<CallHop> {
    let hop = |caller: &FuncKey, callee: String| CallHop {
        caller: caller.clone(),
        callee,
        span,
        path: path.to_path_buf(),
    };
    match via {
        None => vec![hop(caller, callee.fqn())],
        Some(p) => vec![hop(caller, p.fqn()), hop(p, callee.fqn())],
    }
}

/// A `(node, slot, value)` a walk along the followed calls reached ([`RouteStep`]). The slot is
/// the node's parameter, or the parameters a walk of pairs follows together ([`PairSlots`]).
type RouteState<P = u8> = (usize, P, usize);

/// A value a followed call passes (`None`: one heki cannot tell), with the state the walk reached
/// it in and the number of hops from the scope.
type Passed<V, P = u8> = (Option<V>, RouteState<P>, usize);

/// By node and slot, the values the followed calls pass it (`None`: one heki cannot tell),
/// each with the state a walk reached it in, whose route [`Self::route`] builds once a report
/// needs it ([`Reach::passed_values`]).
struct PassedValues<V, P = u8> {
    by_param: FxHashMap<RouteState<P>, Vec<Passed<V, P>>>,
    prior_ids: FxHashMap<NewCond, usize>,
    from: FxHashMap<RouteState<P>, RouteStep<P>>,
}

impl<V, P> Default for PassedValues<V, P> {
    fn default() -> Self {
        Self {
            by_param: FxHashMap::default(),
            prior_ids: FxHashMap::default(),
            from: FxHashMap::default(),
        }
    }
}

impl<V, P: Copy + Eq + std::hash::Hash> PassedValues<V, P> {
    /// What the followed calls pass to slot `p` of node `i`: none when no access asked.
    fn get(&self, i: usize, p: P, write: Option<&Construction>) -> &[Passed<V, P>] {
        let id = match write {
            Some(Construction::Param { cond, .. }) => {
                self.prior_ids.get(cond).copied().unwrap_or(0)
            }
            _ => 0,
        };
        self.by_param.get(&(i, p, id)).map_or(&[], Vec::as_slice)
    }

    /// The hops of a route passing the value of `state` on, from the scope function.
    fn route(&self, nodes: &Nodes, edges: &[Followed<'_>], state: RouteState<P>) -> Vec<CallHop> {
        route_of(nodes, edges, &self.from, state)
    }
}

/// The hops a report's chain is made of, built from the nodes and the followed calls once the
/// report is the first of its kind.
type Chain<'r, 'a> = &'r dyn Fn(&Nodes, &[Followed<'a>]) -> Vec<CallHop>;

/// An item write whose receiver or key comes from a followed call. A write heki ties to a class
/// only through a route passing the class is judged on that route (`receiver`: the object, the
/// state and the hops), under its literal key or the keys passed beside that object.
struct KeyedWrite {
    node: usize,
    site: TypedFieldWriteSite,
    receiver: Option<(PassedObject, RouteState, usize)>,
}

impl KeyedWrite {
    /// The slots [`Reach::passed_keys`] starts from for the write's key parameter.
    fn slots(&self) -> Option<PairSlots> {
        match self.site.key_from {
            EntryKey::Param(p) => Some((Some(p), object_param(self.site.obj_params))),
            _ => None,
        }
    }
}

/// The parameter an object of the parameters `obj_params` is on every path (the lowest one), as
/// the walks along the calls track it; `None` for an object that is no parameter.
fn object_param(obj_params: u64) -> Option<u8> {
    u8::try_from(obj_params.trailing_zeros())
        .ok()
        .filter(|_| obj_params != 0)
}

/// The routes [`Reach::passed_classes`] found for the object of node `i`'s function's parameter
/// `obj_params` ([`object_param`]), with what each passes; `None` for an object that is no
/// parameter, or one no access the search judges is made on.
fn passed_objects<'v, V>(
    objects: &'v PassedValues<V>,
    i: usize,
    obj_params: u64,
    write: Option<&Construction>,
) -> Option<&'v [Passed<V>]> {
    let param = object_param(obj_params)?;
    Some(objects.get(i, param, write)).filter(|passed| !passed.is_empty())
}

/// Whether a write constructing its object when new (`construction`) constructs `object`: a new
/// object, whose containers it owns when the write changes one in place, or an object of any
/// class whose containers the call hands over new.
fn constructs(object: &PassedObject, construction: &Construction) -> bool {
    let (PassedObject::New { owns_containers }
    | PassedObject::Other { owns_containers }
    | PassedObject::Class {
        owns_containers, ..
    }) = object;
    let new = matches!(object, PassedObject::New { .. });
    matches!(construction, Construction::Param { own, .. } if *owns_containers || new && !own)
}

/// The parameters of a node a walk of pairs follows together ([`Reach::passed_keys`]): the one
/// holding a key and the one holding the object it is passed beside, each `None` once a call
/// below fixed its value, or for a write whose object is no parameter.
type PairSlots = (Option<u8>, Option<u8>);

/// A key and the object one chain of calls passes beside it ([`Reach::passed_keys`]), each `None`
/// for one heki cannot tell, or for a write whose object is no parameter.
#[derive(Clone, PartialEq, Eq, Hash)]
struct KeyedObject {
    key: Option<String>,
    object: Option<PassedObject>,
}

/// A class ties writes to the caller. For an object of unknown class the same route must
/// decide whether a write constructs it: another call may pass a typed input to the helper.
#[derive(Clone, PartialEq, Eq, Hash)]
enum PassedObject {
    Class {
        name: Rc<str>,
        via_protocol: Option<Rc<str>>,
        owns_containers: bool,
    },
    /// A later relay can type this object by a protocol the boundary checks.
    Other {
        owns_containers: bool,
    },
    New {
        owns_containers: bool,
    },
}

impl PassedObject {
    /// Whether the object may be an instance of the project class `class`, the class of a typed
    /// site (a member of a union annotation, or a class a test in the helper narrows to). The
    /// class an object is passed as holds it or a subclass, so it may be of `class` where a class
    /// derives from both. A protocol `class` may be implemented by any class, and a new object
    /// is of a class the walk does not tell. An object of another class shares no subclass with
    /// a class a target names ([`object_classes`]).
    fn may_be(&self, decls: &ProjectDecls, families: &ClassFamilies, class: &str) -> bool {
        decls.is_protocol(class)
            || match self {
                Self::Class { name, .. } => families.share_instances(decls, class, name),
                other => matches!(other, Self::New { .. }),
            }
    }
}

/// What a followed call passes to a slot of its callee ([`Reach::passed_values`]).
enum Passes<V, P = u8> {
    /// Values of its own (`None`: one heki cannot tell).
    Values(Vec<Option<V>>),
    /// The caller's own slot, passed as itself.
    Param(P, NewCond),
}

/// How a walk along the followed calls first reached a `(node, slot, value)`: a value
/// [`Reach::passed_values`] tracks, or an object that is not new ([`Reach::handed_objects`],
/// the index of the stores preceding the write).
#[derive(Debug, Clone, Copy)]
enum RouteStep<P = u8> {
    /// A parameter of the scope function, whose value is open or whose object is the caller's.
    ScopeParam,
    /// The followed call (by index) passes the value, or hands an object that is not new.
    Passed(usize),
    /// The followed call (by index) hands on the slot of the state above, its caller's.
    HandedOn(RouteState<P>, usize),
}

/// A step of the walk handing the values down ([`Reach::passed_values`]), one per hop: a state,
/// the middle of a call two hops long (`delivery.via`, [`call_hops`]) on the way to a state, or
/// the walk reaching a route length, where the values passed on routes of that length enter it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DownStep<P> {
    At(RouteState<P>),
    Halfway(RouteState<P>),
    Length(usize),
}

/// The node, parameter and stores preceding a write. Earlier writes may still construct
/// the object when a later one through the same parameter does not.
type ParameterWrite = (usize, u8, NewCond);

/// Without aliases every write to the same parameter shares a route, unless stores under tests
/// may have kept the object before the write, which each call decides. Otherwise a relay may
/// pass different earlier stores back to the caller for each write.
struct EarlierStores {
    aliases: bool,
    conditions: Vec<NewCond>,
    ids: FxHashMap<NewCond, usize>,
}

impl EarlierStores {
    fn new(aliases: bool) -> Self {
        Self {
            aliases,
            conditions: vec![NewCond::default()],
            ids: FxHashMap::default(),
        }
    }

    fn intern(&mut self, cond: &NewCond) -> usize {
        if cond.is_empty() || !self.aliases && !cond.stores_under_tests() {
            return 0;
        }
        *self.ids.entry(cond.clone()).or_insert_with(|| {
            self.conditions.push(cond.clone());
            self.conditions.len() - 1
        })
    }
}

type ParameterRoutes = FxHashMap<(usize, u8, bool, NewCond), Handed>;

/// What the followed calls into a node hand one of its parameters, for the writes its function
/// makes to the object bound there (`Construction::Param`, [`Reach::param_routes`]).
#[derive(Debug, Clone)]
enum Handed {
    /// No checked route witnesses a write outside construction. A route left open at the
    /// earlier-store limit cannot witness one either.
    NoWitness,
    /// The route to the node through its parents hands it another object.
    Other,
    /// Another route does. Share the predecessors so different writes do not keep copies
    /// of an entire chain of calls.
    OtherBy(Rc<FxHashMap<RouteState, RouteStep>>, RouteState),
}

/// A site from the index or a call of a parameter's method that only this search resolves.
#[derive(Clone)]
enum ReachedSite<'a> {
    Indexed(&'a CallSite),
    Method(Rc<CallSite>),
}

impl<'a> ReachedSite<'a> {
    fn site(&self) -> &CallSite {
        match self {
            Self::Indexed(site) => site,
            Self::Method(site) => site,
        }
    }

    fn delivery_to(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        callee: &FuncKey,
        into: Facts,
    ) -> Option<Delivery<'a>> {
        match self {
            Self::Indexed(site) => b.follows(cx, site, callee, into),
            Self::Method(site) => {
                // A method call at its own span never iterates another call's result.
                let delivery = b.follows(cx, site, callee, into)?;
                Some(Delivery {
                    from: delivery.from,
                    into: delivery.into,
                    via: None,
                })
            }
        }
    }
}

/// A call the search followed: from node `from` to node `to`, at `site` of `from`'s function
/// in `path`, running the callee's facts `delivery` (through its `via`, as in [`call_hops`]).
struct Followed<'a> {
    from: usize,
    /// The module node also holds the bodies of the classes it defines.
    owner: Option<&'a FuncKey>,
    to: usize,
    target: usize,
    path: &'a Path,
    call: ReachedSite<'a>,
    delivery: Delivery<'a>,
}

impl Followed<'_> {
    fn bc(&self) -> &BoundCallee {
        &self.call.site().project_callees()[self.target]
    }

    /// Whether the call hands parameter `p` of its callee a new object nothing kept, for writes
    /// after the stores `prior` ([`heki_effect::ProjectIndex::construction_at_call`]; `own`: the
    /// writes change a container in place).
    fn construction(
        &self,
        cx: &CheckContext<'_>,
        p: u8,
        own: bool,
        prior: &NewCond,
    ) -> Construction {
        let call = (self.call.site(), self.bc(), &self.delivery);
        cx.index.construction_at_call(call, p, own, prior)
    }
}

/// The objects the call `edge` binds to parameter `p` of its callee where the callee does not
/// type it ([`EffectSummary::untyped_param_classes`]), and with `annotated` also where it does: a
/// class the boundary `b` names, a base of one, or a protocol declares, or another object, which
/// owns its containers when `owns_containers`.
fn object_classes(
    cx: &CheckContext<'_>,
    b: &Boundary,
    edge: &Followed<'_>,
    p: u8,
    owns_containers: bool,
    annotated: bool,
) -> Vec<Option<PassedObject>> {
    let bc = edge.bc();
    let origin = bc.params.get(usize::from(p));
    let callee = cx.index.summary(&bc.callee);
    // Implementations of a protocol declaring the attribute contribute writes.
    // Its reads are judged by the protocol, just as for typed access sites.
    let mut classes = Vec::new();
    if let Some((o, s)) = origin.zip(callee) {
        let protocol = o
            .rare()
            .implementers
            .as_ref()
            .and(o.typed_instance.as_deref());
        let held: Vec<&String> = if annotated {
            o.instance_classes().collect()
        } else {
            s.untyped_param_classes(p, o).collect()
        };
        let named = |class: &str| {
            (b.forbid_reads.iter().chain(&b.forbid_writes)).any(|t| t.classes.contains(class))
        };
        for class in held {
            // An object passed as a base of a named class may be an instance of the named one.
            let relevant = protocol.is_some()
                || named(class)
                || b.families.names_subclass(cx.decls, class, named);
            let object = if relevant {
                PassedObject::Class {
                    name: Rc::from(class.as_str()),
                    via_protocol: protocol.filter(|&name| name != class).map(Rc::from),
                    owns_containers,
                }
            } else {
                PassedObject::Other { owns_containers }
            };
            classes.push(Some(object));
        }
        if !classes.is_empty() && o.of_unlisted_protocol() {
            classes.push(None);
        }
    }
    classes
}

/// The objects of the argument the call `edge` binds to parameter `p` of its callee, where the
/// walks know no more of it ([`object_classes`] with `annotated`; `None`: one heki cannot tell).
/// A callee typing the parameter with a union has a typed site for each member, and the
/// argument's own class tells which member the object is.
fn argument_objects(
    cx: &CheckContext<'_>,
    b: &Boundary,
    edge: &Followed<'_>,
    p: u8,
    owns_containers: bool,
) -> Vec<Option<PassedObject>> {
    let mut objects = object_classes(cx, b, edge, p, owns_containers, true);
    if objects.is_empty() {
        objects.push(None);
    }
    objects
}

/// What the call `edge` passes as the object of parameter `p` of its callee, for writes after
/// the stores `prior` ([`Reach::passed_classes`]).
fn passed_object(
    cx: &CheckContext<'_>,
    b: &Boundary,
    edge: &Followed<'_>,
    p: u8,
    prior: &NewCond,
) -> Passes<PassedObject> {
    // A typed relay can supply the class while its caller supplies the fresh
    // object. Follow that parameter first, then bind the class on each route.
    let owns = b.allow_fresh
        && b.checks_writes()
        && match edge.construction(cx, p, true, prior) {
            Construction::Param { param, cond, .. } => return Passes::Param(param, cond),
            other => other == Construction::Yes,
        };
    let classes = object_classes(cx, b, edge, p, owns, false);
    let origin = edge.bc().params.get(usize::from(p));
    match origin.and_then(|o| o.param.as_ref()) {
        _ if !classes.is_empty() => Passes::Values(classes),
        Some(&(q, None)) => Passes::Param(q, NewCond::default()),
        _ if b.allow_fresh && edge.construction(cx, p, false, prior) == Construction::Yes => {
            Passes::Values(vec![Some(PassedObject::New {
                owns_containers: owns,
            })])
        }
        _ => Passes::Values(argument_objects(cx, b, edge, p, owns)),
    }
}

/// The objects parameter `p` of the callee of `edge` holds when its caller's parameter, which the
/// call passes as itself, holds `value` ([`Reach::passed_classes`]).
fn forwarded_objects(
    cx: &CheckContext<'_>,
    b: &Boundary,
    edge: &Followed<'_>,
    p: u8,
    prior: &NewCond,
    value: Option<&PassedObject>,
) -> Vec<Option<PassedObject>> {
    let owns = match value {
        Some(
            PassedObject::New { owns_containers }
            | PassedObject::Other { owns_containers }
            | PassedObject::Class {
                owns_containers, ..
            },
        ) => *owns_containers,
        _ => false,
    };
    let mut rebound = object_classes(cx, b, edge, p, owns, false);
    if rebound.is_empty() {
        // A helper retaining the object ends its freshness, but preserves its class.
        let inherited = value.cloned().and_then(|mut object| {
            match &mut object {
                PassedObject::New { .. } => {
                    if !matches!(
                        edge.construction(cx, p, false, prior),
                        Construction::Param { .. }
                    ) {
                        return None;
                    }
                }
                PassedObject::Class {
                    owns_containers, ..
                }
                | PassedObject::Other { owns_containers } => {
                    *owns_containers = owns
                        && matches!(
                            edge.construction(cx, p, true, prior),
                            Construction::Param { .. }
                        );
                }
            }
            Some(object)
        });
        match inherited {
            Some(object) => rebound.push(Some(object)),
            None => rebound = argument_objects(cx, b, edge, p, false),
        }
    }
    rebound
}

/// The hops of the route a walk along the followed calls `edges` first reached `state` by
/// ([`RouteStep`]), from the scope function (`nodes[0]`).
fn route_of<P: Copy + Eq + std::hash::Hash>(
    nodes: &Nodes,
    edges: &[Followed<'_>],
    from: &FxHashMap<RouteState<P>, RouteStep<P>>,
    mut state: RouteState<P>,
) -> Vec<CallHop> {
    let mut calls = Vec::new();
    let top = loop {
        match from[&state] {
            RouteStep::ScopeParam => break 0,
            RouteStep::Passed(e) => {
                calls.push(e);
                break edges[e].from;
            }
            RouteStep::HandedOn(above, e) => {
                calls.push(e);
                state = above;
            }
        }
    };
    let mut chain = chain_to(nodes, top);
    for e in calls.into_iter().rev() {
        let edge = &edges[e];
        let caller = edge.owner.unwrap_or(&nodes[edge.from].0);
        let callee = &nodes[edge.to].0;
        let at = (edge.path, edge.call.site().span);
        chain.extend(call_hops(caller, at, edge.delivery.via, callee));
    }
    chain
}

/// Hops from the scope function down to node `i`.
fn chain_to(nodes: &Nodes, mut i: usize) -> Vec<CallHop> {
    let mut chain = Vec::new();
    while let Some((parent, hops)) = &nodes[i].2 {
        chain.extend(hops.iter().rev().cloned());
        i = *parent;
    }
    chain.reverse();
    chain
}

/// The first (shortest) reached violation of one kind, and every distinct site of that kind the
/// scope function reaches (`Diagnostic::sites`).
struct Found {
    /// From the scope function; ends at the sink for an effect and at the target for a call.
    chain: Vec<CallHop>,
    /// The write or read itself (reported there when the scope function holds it).
    span: Span,
    /// The kind of the first site (`direct_attr`, ..., or `calls` / `constructs`).
    kind: &'static str,
    /// The entry of the boundary the first site matched, when its key does not tell it (a
    /// `forbid-writes` write or a `forbid-reads` read, an item write under a key heki cannot
    /// tell): its list and place.
    entry: Option<(&'static str, usize)>,
    sites: BTreeSet<SiteId>,
    /// What each of [`Self::sites`] is, for the kinds whose reports list their sites (what a
    /// boundary cannot judge, `Diagnostic::unresolved_sites`); empty for the others.
    listed: BTreeMap<SiteId, Listed>,
    /// What each of [`Self::sites`] of a `forbid-calls` report calls of the targets it matches,
    /// as a baseline keys the report ([`called_members`]): the targets may name it by a glob
    /// or by another spelling. Empty for the other kinds, which name what they reach.
    called: BTreeMap<SiteId, String>,
}

/// A site a report lists, at `span` of `path`: its line and column are rendered with the report.
struct Listed {
    path: std::path::PathBuf,
    span: Span,
    /// The function holding the site, by fully qualified name.
    function: String,
    what: ListedWhat,
}

enum ListedWhat {
    Call {
        callee: Option<String>,
        reason: &'static str,
        parameter: Option<String>,
    },
    Write {
        attribute: Option<String>,
        kind: &'static str,
    },
    Read {
        attribute: Option<String>,
        kind: &'static str,
    },
}

/// The sites `found` lists ([`Diagnostic::unresolved_sites`]), placed and ordered by place when
/// their report is rendered.
fn listed_sites(found: &Found) -> Vec<UnresolvedSite> {
    (found.listed.values())
        .map(|l| {
            let (line, column) = (0, 0);
            let (path, function) = (l.path.clone(), l.function.clone());
            match &l.what {
                ListedWhat::Call {
                    callee,
                    reason,
                    parameter,
                } => UnresolvedSite::Call(UnresolvedCall {
                    path,
                    line,
                    column,
                    function,
                    callee: callee.clone(),
                    reason: (*reason).to_owned(),
                    parameter: parameter.clone(),
                    span: l.span,
                }),
                ListedWhat::Write { attribute, kind } => UnresolvedSite::Write(UnresolvedWrite {
                    path,
                    line,
                    column,
                    function,
                    attribute: attribute.clone(),
                    kind: (*kind).to_owned(),
                    span: l.span,
                }),
                ListedWhat::Read { attribute, kind } => UnresolvedSite::Read(UnresolvedRead {
                    path,
                    line,
                    column,
                    function,
                    attribute: attribute.clone(),
                    kind: (*kind).to_owned(),
                    access: ReadAccess::Read,
                    span: l.span,
                }),
            }
        })
        .collect()
}

thread_local! {
    /// The notes, keyed writes, and refused callees of the searches on this thread so far
    /// ([`facts_made`]).
    static NOTED: Cell<u64> = const { Cell::new(0) };
}

/// How many facts the searches on this thread have made so far: each site noted, also one noted
/// before, each write left to the keys the calls pass, each callee the allowances refuse, and
/// each allowance mark. A search compares it around the steps of a node ([`Reach::keep_quiet`]).
fn facts_made() -> u64 {
    NOTED.get() + crate::allowance_uses::marks_made()
}

fn count_fact() {
    NOTED.set(NOTED.get() + 1);
}

/// Record `site` under `key`, keeping the first violation `first` builds; the record.
fn note<K: Ord>(
    map: &mut BTreeMap<K, Found>,
    key: K,
    site: SiteId,
    first: impl FnOnce() -> (Vec<CallHop>, Span, &'static str),
) -> &mut Found {
    count_fact();
    let found = map.entry(key).or_insert_with(|| {
        let (chain, span, kind) = first();
        Found {
            chain,
            span,
            kind,
            entry: None,
            sites: BTreeSet::new(),
            listed: BTreeMap::new(),
            called: BTreeMap::new(),
        }
    });
    found.sites.insert(site);
    found
}

impl Found {
    /// What a `forbid-calls` report reaches ([`Found::called`]), each callee with the sites
    /// calling it, `None` for a report of another kind.
    fn called_reached(&self) -> Option<Vec<Reached>> {
        let mut sites: BTreeMap<String, u32> = BTreeMap::new();
        for called in self.called.values() {
            *sites.entry(format!("calls:{called}")).or_default() += 1;
        }
        let reached = sites
            .into_iter()
            .map(|(name, sites)| Reached { name, sites });
        (!self.called.is_empty()).then(|| reached.collect())
    }
}

/// [`note`] for a site the report lists, which `listed` describes ([`Found::listed`]).
fn note_listed<K: Ord>(
    map: &mut BTreeMap<K, Found>,
    key: K,
    site: SiteId,
    first: impl FnOnce() -> (Vec<CallHop>, Span, &'static str),
    listed: impl FnOnce() -> Listed,
) {
    let found = note(map, key, site.clone(), first);
    found.listed.entry(site).or_insert_with(listed);
}

/// By [`CatalogToken`], the first access of a scope function that the token forbids (a read or
/// a write of the environment, or a call giving a value that changes from run to run): its kind
/// and name, and every distinct site the token forbids.
type EnvironmentFound = BTreeMap<CatalogToken, (Found, EnvironmentUse, String)>;

/// Record the access `site` that `token` forbids, keeping the first one `first` builds.
fn note_environment(
    found: &mut EnvironmentFound,
    (token, how): (CatalogToken, EnvironmentUse),
    site: SiteId,
    first: impl FnOnce() -> (Vec<CallHop>, Span, AccessKind, String),
) {
    count_fact();
    let (found, _, _) = found.entry(token).or_insert_with(|| {
        let (chain, span, kind, name) = first();
        let found = Found {
            chain,
            span,
            kind: kind.describe(),
            entry: None,
            sites: BTreeSet::new(),
            listed: BTreeMap::new(),
            called: BTreeMap::new(),
        };
        (found, how, name)
    });
    found.sites.insert(site);
}

/// The target of a reported write or read of the member `attr` of `class`: the `forbid-writes`
/// or `forbid-reads` entry `t` it matches, with a glob attribute part replaced by the attribute
/// (`DataModel.*` -> `DataModel.fields`), so accesses on a subclass instance keep the class the
/// configuration names. An entry with a key and an items target name themselves, and an
/// attribute table, whose text names no one member, names the member ([`member_text`]).
fn forbidden_text(t: &ContractTarget, class: &str, attr: &str) -> String {
    if t.is_table() {
        return member_text(class, attr, t.key.as_deref());
    }
    match split_last_dot(&t.text) {
        Some((holder, pattern))
            if t.key.is_none() && !t.names_items() && has_glob_syntax(pattern) =>
        {
            format!("{holder}.{attr}")
        }
        _ => t.text.clone(),
    }
}

/// A read the boundary may not judge ([`Reach::collect_untyped_reads`]): the name read
/// (`None`: a name heki cannot read), and the read entries it may be one of.
struct UnjudgedRead<'t> {
    name: Option<&'t str>,
    /// The class of the object, for a name computed at run time on an object of a known class.
    class: Option<&'t str>,
    entries: Vec<&'t ContractTarget>,
    kind: ReadKind,
    span: Span,
    obj_params: u64,
    /// The state of the walk passing the object in, for a parameter's
    /// ([`Reach::passed_classes`]); `None`: the route to the node.
    route: Option<RouteState>,
}

/// The entries of a boundary for one kind of access ([`forbidden_name`]).
struct NameEntries<'b> {
    allowances: &'b [ContractTarget],
    /// The uses of `allowances`.
    marks: &'b EntryMarks,
    /// The forbidden entries, with their key.
    forbidden: (&'static str, &'b [ContractTarget]),
}

/// What a boundary forbids the access of `name` (`module:name`), a name of a project module's
/// namespace, as, as it forbids an attribute access: the [`forbidden_text`] of the first
/// forbidden entry naming it, with that entry. Nothing when an allowance names it, which then
/// counts as used if the access is forbidden.
fn forbidden_name(name: &str, e: &NameEntries<'_>) -> Option<(String, EntryPlace)> {
    let hits = |entries: &[ContractTarget]| -> Vec<usize> {
        (entries.iter().enumerate())
            .filter(|(_, t)| t.names_module_name(name))
            .map(|(k, _)| k)
            .collect()
    };
    let allowing = hits(e.allowances);
    if !allowing.is_empty() && !e.marks.is_on() {
        return None;
    }
    let (key, forbidden) = e.forbidden;
    let &position = hits(forbidden).first()?;
    if !allowing.is_empty() {
        allowing.into_iter().for_each(|k| e.marks.set(k));
        return None;
    }
    let entry = &forbidden[position].text;
    // A glob entry stands for the name accessed, written as a dotted name.
    let text = match has_glob_syntax(entry) {
        true => name.replacen(':', ".", 1),
        false => entry.clone(),
    };
    Some((text, (key, position)))
}

/// What a forbidden write is reported as: the [`forbidden_text`] of the `forbid-writes` entry it
/// matches, unless `allow-writes` names it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum WriteBucket {
    Forbidden(String),
    /// An item write of the container `Class.attr` under a key heki cannot tell, where the
    /// boundary names entries of it.
    UnresolvedKey(String),
}

/// The part of the call graph one scope function reaches. A node is a function's facts of one
/// kind (`Facts`): its body, or what iterating the object it returns runs (a function returning
/// a generator hands out the generator's body, which runs where the object is iterated).
struct Reach<'a> {
    nodes: Nodes,
    /// By node: the parameters of its function that the path to it binds to an initializer's
    /// own `self`, with that initializer's node ([`initializing_at`]).
    initializing: Vec<Option<(usize, u64)>>,
    /// By node: where it runs relative to the scope's thread ([`Place`]).
    place: Vec<Place>,
    /// A known receiver on one route never decides the call on another route.
    receivers: Vec<Receivers>,
    judged_members: FxHashSet<(usize, Span)>,
    /// Followed call edges.
    edges: Vec<Followed<'a>>,
    exec: BTreeMap<ExecEffectKind, Found>,
    /// By the place of a library call and an effect: the targets of the call the boundary forbids
    /// for it, those the call leaves out included (`CallSite::left_out`): an exact claim that the
    /// call runs one of several is the boundary's only where each is (`Diagnostic::claim_sinks`).
    forbidden_targets: BTreeMap<(&'a std::path::Path, u32, ExecEffectKind), BTreeSet<String>>,
    writes: BTreeMap<WriteBucket, Found>,
    /// The item writes whose receiver or key the followed calls pass ([`Self::passed_values`]).
    keyed_writes: Vec<KeyedWrite>,
    /// The writes under a name that is a parameter of the function writing
    /// (`setattr(self, key, v)`, `self.__dict__[key] = v`), by node and parameter: the names
    /// are the string constants the followed calls pass ([`Self::passed_values`]).
    keyed_names: Vec<(usize, u8, UnresolvedWriteSite)>,
    /// With `fresh-objects = "allow"`, what the followed calls hand the parameters whose objects
    /// the reached functions write, by node, parameter, and whether the write changes a container
    /// in place ([`Self::param_routes`]).
    param_routes: ParameterRoutes,
    /// By the name read, as [`forbidden_text`] writes it.
    reads: BTreeMap<String, Found>,
    /// By the `forbid-calls` indices a call matches ([`called_targets`]).
    calls: BTreeMap<Vec<usize>, Found>,
    environment: EnvironmentFound,
    /// What the boundary cannot judge (`unresolved = "report"`), by kind.
    unjudged: BTreeMap<Unjudged, Found>,
    /// The callees the allowances refuse, with marks on ([`Boundary::judge_refused`]).
    refused: Vec<Refused>,
    /// By entry of `refused`: the node calling the callee, and the callee as the call binds it
    /// ([`Self::into_refused`]).
    refused_at: Vec<(usize, BoundCallee)>,
    /// Whether the search stopped where the budget of its contract's searches was spent
    /// ([`Boundary::search_budget`]).
    cut: bool,
    /// Whether a walk along the followed calls spent its budget: its answers are partial.
    walk_spent: Cell<bool>,
    /// The scope function's definition.
    start_span: Span,
    /// The code of the start the search counts ([`Self::facts`]), and the code of its module by
    /// owner when it is one owner's.
    root: RootCode,
    module: Option<&'a ModuleCode<'a>>,
}

/// Whether one of `spans` holds `span`.
fn within(spans: &[Span], span: Span) -> bool {
    (spans.iter()).any(|s| s.start <= span.start && span.end <= s.end)
}

/// The code of the function a search starts from that the search counts ([`Reach::facts`]): all
/// of it, the lambdas it starts from, when they share their key with lambdas no scope selects,
/// or the code of one owner of a module's code ([`ModuleCode`]).
#[derive(Clone)]
enum RootCode {
    Whole,
    /// The lambdas of a key at these spans.
    Lambdas(Vec<Span>),
    /// The code of the module body (`0`) or of a class whose statement it runs, by its place in
    /// [`Owners::keys`].
    Owner(u32),
}

/// The owners of a module's code ([`ModuleCode`]): the module body and the classes whose
/// statements it runs.
struct Owners {
    /// The module body (`0`), then each class once.
    keys: Vec<FuncKey>,
    by_key: FxHashMap<FuncKey, u32>,
    /// The class statements by start: span, owner, and the innermost statement around it.
    statements: Vec<(Span, u32, Option<usize>)>,
    /// The statements of the class bodies heki does not model, by span: such a body is one call
    /// of an unknown callable at the whole statement, decorators included
    /// ([`heki_ir::UNMODELED`]).
    opaque: FxHashMap<Span, u32>,
    /// By owner: whether its code runs code heki does not model (`eval`, `vars()`), from the A1
    /// hazards of the module body and of the class bodies, which the summary
    /// (`EffectSummary::unknown_calls`) has only for all of them.
    unmodeled: Vec<bool>,
    /// The steps of [`Self::owner_of`], and one per fact a search takes ([`Reach::facts`]).
    steps: Budget,
}

impl Owners {
    /// The owners of the code of the module body `module` that runs the class statements
    /// `classes`, among the functions `ir` of the module.
    fn new(module: FuncKey, classes: &[ClassOwner], ir: &[IrFunction]) -> Self {
        let mut owners = Self {
            keys: vec![module.clone()],
            by_key: FxHashMap::from_iter([(module, 0)]),
            statements: Vec::with_capacity(classes.len()),
            opaque: FxHashMap::default(),
            unmodeled: Vec::new(),
            steps: Budget::unmetered("eff_rules::ModuleCode"),
        };
        owners.place_statements(classes);
        owners.read_hazards(ir);
        owners
    }

    fn place_statements(&mut self, classes: &[ClassOwner]) {
        let mut sorted: Vec<&ClassOwner> = classes.iter().collect();
        sorted.sort_by_key(|c| c.span.start);
        // The statements holding the one placed last, innermost last.
        let mut around: Vec<usize> = Vec::new();
        for c in sorted {
            let next = self.keys.len() as u32;
            let owner = *self.by_key.entry(c.class.clone()).or_insert(next);
            if owner == next {
                self.keys.push(c.class.clone());
            }
            while let Some(&k) = around.last()
                && self.statements[k].0.end < c.span.end
            {
                around.pop();
            }
            self.statements
                .push((c.span, owner, around.last().copied()));
            around.push(self.statements.len() - 1);
        }
        self.unmodeled = vec![false; self.keys.len()];
    }

    /// [`Self::opaque`] and [`Self::unmodeled`]. A hazard of a class body is the class's wherever
    /// it is: the hazard of a body heki does not model spans the whole statement.
    fn read_hazards(&mut self, ir: &[IrFunction]) {
        for g in ir
            .iter()
            .filter(|g| g.is_class_body && !g.a1_hazards.is_empty())
        {
            let Some(owner) = self.statement_at(g.undecorated) else {
                continue;
            };
            self.unmodeled[owner as usize] = true;
            if (g.a1_hazards.iter()).any(|h| h.kind == heki_ir::UNMODELED) {
                self.opaque.insert(g.span, owner);
            }
        }
        for g in ir.iter().filter(|g| g.is_module_body) {
            for h in &g.a1_hazards {
                let owner = self.owner_of(h.span);
                self.unmodeled[owner as usize] = true;
            }
        }
    }

    /// The owner of the class statement at `span`.
    fn statement_at(&self, span: Span) -> Option<u32> {
        let k = self.statements.partition_point(|s| s.0.start < span.start);
        (self.statements.get(k)).and_then(|s| (s.0 == span).then_some(s.1))
    }

    /// The owner of the code at `span`: the class of the innermost class statement holding it,
    /// else the module body. A step per statement it looks at.
    fn owner_of(&self, span: Span) -> u32 {
        self.steps.take(1);
        if let Some(&owner) = self.opaque.get(&span) {
            return owner;
        }
        // Statements are nested or apart, so the one holding `span` is the last one starting
        // before it or a statement around that one.
        let starting = self.statements.partition_point(|s| s.0.start <= span.start);
        let mut at = starting.checked_sub(1);
        while let Some(k) = at {
            let (statement, owner, around) = self.statements[k];
            if span.end <= statement.end {
                return owner;
            }
            self.steps.take(1);
            at = around;
        }
        0
    }
}

/// The facts of one list of a module's code by owner ([`ModuleCode`]): those of owner `o` are
/// `facts[starts[o]..starts[o + 1]]`, in the order of the list.
struct ByOwner<T> {
    facts: Vec<T>,
    starts: Vec<usize>,
}

impl<T: Copy> ByOwner<T> {
    fn new(owners: &Owners, all: impl IntoIterator<Item = T>, span: impl Fn(T) -> Span) -> Self {
        let mut owned: Vec<(u32, T)> = (all.into_iter())
            .map(|f| (owners.owner_of(span(f)), f))
            .collect();
        owned.sort_by_key(|(o, _)| *o);
        let mut starts = vec![0; owners.keys.len() + 1];
        for (o, _) in &owned {
            starts[*o as usize + 1] += 1;
        }
        for o in 1..starts.len() {
            starts[o] += starts[o - 1];
        }
        let facts = owned.into_iter().map(|(_, f)| f).collect();
        Self { facts, starts }
    }

    fn of(&self, owner: u32) -> &[T] {
        let o = owner as usize;
        &self.facts[self.starts[o]..self.starts[o + 1]]
    }
}

/// The code of a module whose module body runs class statements
/// ([`heki_effect::FileSummary::class_owners`]). The module body's summary holds the facts of
/// those class bodies too, and the code of such a statement is the class's
/// ([`heki_effect::ProjectIndex::owner_at`]), a scope of its own searched from the module body.
/// Each fact is given its owner once per module, so that the searches of a module of many
/// classes take time linear in its facts.
struct ModuleCode<'a> {
    owners: Owners,
    sites: ByOwner<(&'a Path, &'a CallSite)>,
    references: ByOwner<(&'a Path, &'a CallSite)>,
    external: ByOwner<(&'a Path, &'a ExternalAccess)>,
    blind: ByOwner<&'a BlindCall>,
    field_writes: ByOwner<&'a TypedFieldWriteSite>,
    field_reads: ByOwner<&'a TypedFieldReadSite>,
    unresolved_writes: ByOwner<&'a UnresolvedWriteSite>,
    unresolved_accesses: ByOwner<&'a UnresolvedAccessSite>,
    computed_reads: ByOwner<&'a ComputedRead>,
}

impl<'a> ModuleCode<'a> {
    /// The code of `unit`'s module, when its module body runs class statements.
    fn of_unit<'c: 'a, 's: 'a, 'r: 'a>(
        cx: &CheckContext<'c>,
        unit: &ModuleUnit<'_>,
        (sites, references): (&SitesByCaller<'s>, &SitesByCaller<'r>),
    ) -> Option<Self> {
        let index: &'c heki_effect::ProjectIndex = cx.index;
        let file = index.files.get(&unit.input.path)?;
        let classes = file.class_owners();
        if classes.is_empty() {
            return None;
        }
        let ir = &unit.input.ir.functions;
        let module = CheckContext::key(unit, ir.iter().find(|f| f.is_module_body)?);
        let owners = Owners::new(module.clone(), classes, ir);
        let sites = sites.get(&module).into_iter().flatten().copied();
        let references = references.get(&module).into_iter().flatten().copied();
        let external = cx.external_accesses(&module);
        let lists = index.summary(&module).into_iter();
        let field_writes = lists.clone().flat_map(|s| &s.typed_field_write_sites);
        let field_reads = lists.clone().flat_map(|s| &s.typed_field_read_sites);
        let unresolved_writes = lists.clone().flat_map(|s| &s.unresolved_write_sites);
        let unresolved_accesses = lists.clone().flat_map(|s| &s.unresolved_access_sites);
        let computed_reads = lists.flat_map(|s| s.computed_reads.iter().flat_map(|c| c.iter()));
        Some(Self {
            sites: ByOwner::new(&owners, sites, |(_, s)| s.span),
            references: ByOwner::new(&owners, references, |(_, s)| s.span),
            external: ByOwner::new(&owners, external, |(_, a)| a.span),
            blind: ByOwner::new(&owners, file.blind_calls_of(&module), |c| c.span),
            field_writes: ByOwner::new(&owners, field_writes, |w| w.place.span),
            field_reads: ByOwner::new(&owners, field_reads, |r| r.span),
            unresolved_writes: ByOwner::new(&owners, unresolved_writes, |w| w.span),
            unresolved_accesses: ByOwner::new(&owners, unresolved_accesses, |a| a.span),
            computed_reads: ByOwner::new(&owners, computed_reads, |c| c.span),
            owners,
        })
    }
}

/// The facts of a node [`Reach::facts`] counts.
#[derive(Clone)]
enum StartFacts<'r, T, I> {
    Own(std::iter::Copied<std::slice::Iter<'r, T>>),
    Within(std::vec::IntoIter<T>),
    All(I),
}

impl<T: Copy, I: Iterator<Item = T>> Iterator for StartFacts<'_, T, I> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Self::Own(facts) => facts.next(),
            Self::Within(facts) => facts.next(),
            Self::All(facts) => facts.next(),
        }
    }
}

/// What an effect boundary cannot judge in its reach.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Unjudged {
    /// A call heki cannot resolve, a function it does not model, or a body only a stub declares.
    Calls,
    /// A write heki cannot tie to an attribute the boundary names: on an instance of a project
    /// class (fqn) under a name computed at run time, or on an object of unknown class (`None`)
    /// of an attribute by name (`None`: a name computed at run time).
    Writes(Option<String>, Option<String>),
    /// A write of a name computed at run time in the namespace of a project module (fqn).
    ModuleWrites(String),
    /// A write of a name (`None`: one computed at run time) in the namespace of a module heki
    /// does not name, through a value that may be any module.
    AnyModuleWrites(Option<String>),
    /// A read of an attribute the boundary names on an object of unknown class (by name), or
    /// under a name computed at run time on an object that may have one (`None`).
    Reads(Option<String>),
}

impl<'a> Reach<'a> {
    /// Search from `start` over the call sites of `sites.0`; `sites.1` holds the reference
    /// sites, which count as calls of `forbid-calls` entries with `references = "calls"`.
    fn search<'c: 'a>(
        cx: &CheckContext<'c>,
        sites: (&SitesByCaller<'a>, &SitesByCaller<'a>),
        b: &Boundary,
        (start, start_span): (&FuncKey, Span),
        root: (RootCode, Option<&'a ModuleCode<'a>>),
    ) -> Self {
        let start_facts = cx
            .index
            .summary(start)
            .map_or(Facts::Body, EffectSummary::body_facts);
        let start = (
            start.clone(),
            start_facts,
            Place::Caller,
            Receivers::default(),
        );
        Self::search_from(cx, sites, b, (start, start_span), root)
    }

    /// Search from the node `start` on, as [`Self::search`] does from a scope function. A state
    /// an earlier search with the boundary found quiet ([`Boundary::quiet`]) is not expanded:
    /// nothing it reaches holds a fact for the boundary. Where a budget could run out otherwise
    /// than with every state expanded, the search runs again expanding every state, and the
    /// first one leaves no mark: `receiver_steps` could run out within a closure it skipped,
    /// which takes at most what the memo keeps, and the walks along the calls have budgets sized
    /// by the graph, which is smaller without the closures. The marks of the allowances are the
    /// only thing a search changes outside it.
    fn search_from<'c: 'a>(
        cx: &CheckContext<'c>,
        sites: (&SitesByCaller<'a>, &SitesByCaller<'a>),
        b: &Boundary,
        start: (ReachNode, Span),
        root: (RootCode, Option<&'a ModuleCode<'a>>),
    ) -> Self {
        // The bare contract's searches share one budget, spent as they walk: they skip nothing.
        let skips = b.search_budget.is_none() && !b.quiet.borrow().is_empty();
        if skips
            && let Some(reach) = crate::allowance_uses::holding_marks(|| {
                Self::walk_from(cx, sites, b, (start.clone(), root.clone()), true)
            })
        {
            return reach;
        }
        Self::walk_from(cx, sites, b, (start, root), false).expect("a search skipping nothing ends")
    }

    /// [`Self::search_from`], skipping the quiet states when `skip`: `None` where a budget could
    /// run out otherwise than with every state expanded.
    fn walk_from<'c: 'a>(
        cx: &CheckContext<'c>,
        sites: (&SitesByCaller<'a>, &SitesByCaller<'a>),
        b: &Boundary,
        (((start, start_facts, start_place, receivers), start_span), (root, module)): (
            (ReachNode, Span),
            (RootCode, Option<&'a ModuleCode<'a>>),
        ),
        skip: bool,
    ) -> Option<Self> {
        let (sites, references) = sites;
        let mut reach = Self {
            nodes: vec![(start.clone(), start_facts, None)],
            initializing: vec![None],
            place: vec![start_place],
            receivers: vec![receivers.clone()],
            judged_members: FxHashSet::default(),
            edges: Vec::new(),
            exec: BTreeMap::new(),
            forbidden_targets: BTreeMap::new(),
            writes: BTreeMap::new(),
            keyed_writes: Vec::new(),
            keyed_names: Vec::new(),
            param_routes: FxHashMap::default(),
            reads: BTreeMap::new(),
            calls: BTreeMap::new(),
            environment: BTreeMap::new(),
            unjudged: BTreeMap::new(),
            refused: Vec::new(),
            refused_at: Vec::new(),
            cut: false,
            walk_spent: Cell::new(false),
            start_span,
            root,
            module,
        };
        let mut index_of = NodeIndex::default();
        // The classes this search binds to helpers' parameters, and the methods it resolves
        // on them, in proportion to the project's callers.
        let receiver_steps = Budget::of_graph("eff_rules::Reach::parameter_methods", sites.len());
        // The states the search visits, a node per function, facts, place, and receiver classes.
        // Unmetered: the search reports what it reaches. Counted for `--walk-steps`, since a state
        // whose classes resolve no method takes no step of `receiver_steps`.
        let states = Budget::unmetered("eff_rules::Reach::states");
        if matches!(reach.root, RootCode::Whole) {
            index_of
                .plain
                .insert((start, start_facts, start_place, receivers), 0);
        }
        // By node: whether it runs its function's body, and the search judges it.
        let mut bodies: Vec<bool> = Vec::new();
        let mut log = NodeFacts::default();
        // The most the closures skipped so far take of `receiver_steps`, which the search with
        // them expanded would take on top of what this one takes.
        let mut skipped = None;
        let mut i = 0;
        while i < reach.nodes.len() {
            states.take(1);
            if let Some(most) = skip.then(|| reach.quiet_closure(b, i)).flatten() {
                skipped = Some(skipped.unwrap_or(0) + most);
                bodies.push(false);
                log.skip(most);
                i += 1;
                continue;
            }
            let (func, facts) = (reach.nodes[i].0.clone(), reach.nodes[i].1);
            // The node runs the function's own body, or only what its returned object hands out
            // (the `Return` sites of the object its calls return).
            let runs_body = cx
                .index
                .summary(&func)
                .is_some_and(|s| facts == s.body_facts());
            let into = if runs_body {
                Facts::Body
            } else {
                Facts::Result
            };
            bodies.push(runs_body);
            let before = (facts_made(), receiver_steps.taken(), reach.edges.len());
            let all = sites.get(&func).map_or(&[][..], Vec::as_slice);
            let own = reach.own_sites(i, all, |m| &m.sites);
            // The node's steps: itself, its call sites, and each project callee they may call,
            // checked whether the search follows it or not.
            let methods = if runs_body && !reach.receivers[i].0.is_empty() {
                reach.parameter_methods(cx, (i, &func), &b.parameter_methods, &receiver_steps)
            } else {
                Vec::new()
            };
            let calls = own
                .iter()
                .map(|&(path, site)| (path, ReachedSite::Indexed(site)));
            let callees: usize = calls
                .clone()
                .chain(methods.iter().cloned())
                .map(|(_, s)| s.site().project_callees().len())
                .sum();
            if !b.takes(1 + own.len() + methods.len() + callees) {
                reach.cut = true;
                return Some(reach);
            }
            let held = reach.initialized_by(cx, i);
            if b.checks_reads() && runs_body {
                reach.collect_reads(cx, b, i, &func);
            }
            if runs_body {
                reach.collect_external(cx, b, i, &func);
            }
            let owner = reach.owner_name(i);
            let named = owner.unwrap_or(&func);
            for (path, call) in calls.chain(methods) {
                let site = call.site();
                if reach.outside_root(i, site.span) {
                    continue;
                }
                let hop = |caller: &FuncKey, callee: String| CallHop {
                    caller: caller.clone(),
                    callee,
                    span: site.span,
                    path: path.to_path_buf(),
                };
                if b.calls && runs_body && !b.stops_call(cx, site) {
                    reach.note_calls(cx, b, (i, &func), (path, site), false);
                }
                match &site.target {
                    CallTarget::Layer2 {
                        symbol, effects, ..
                    } => {
                        let on_full = cx.index.while_full_effects(site).into_iter().flatten();
                        let mut forbidden = (effects.iter().chain(on_full))
                            .filter(|e| b.effects.contains_key(*e) && !reach.place[i].hides(**e));
                        if !runs_body || b.allows_symbol(cx, symbol) {
                            if runs_body && forbidden.next().is_some() {
                                b.mark_named(cx, symbol, symbol);
                            }
                            continue;
                        }
                        for e in forbidden {
                            let place = (path, site.span.start, *e);
                            let targets = reach.forbidden_targets.entry(place).or_default();
                            targets.insert(symbol.clone());
                            // A target the call leaves out is no finding of its own.
                            if site.left_out() {
                                continue;
                            }
                            let nodes = &reach.nodes;
                            note(&mut reach.exec, *e, (func.fqn(), site.span), || {
                                let mut chain = chain_to(nodes, i);
                                chain.push(hop(named, symbol.clone()));
                                (chain, site.span, "")
                            });
                        }
                    }
                    CallTarget::Project(callees) => {
                        for (target, bc) in callees.iter().enumerate() {
                            let place = reach.place[i].below(site);
                            let receivers = reach.receivers[i].passed(cx, bc, &receiver_steps);
                            let Some(d) = call.delivery_to(cx, b, &bc.callee, into) else {
                                reach.note_refused(cx, b, (i, site), bc, (into, place, receivers));
                                continue;
                            };
                            let initializing = held.and_then(|h| initializing_at(h, bc));
                            let node = (bc.callee.clone(), d.from, place, receivers);
                            let hops = call_hops(named, (path, site.span), d.via, &bc.callee);
                            let j = reach.node(&mut index_of, node, initializing, (i, hops));
                            reach.edges.push(Followed {
                                from: i,
                                owner,
                                to: j,
                                target,
                                path,
                                call: call.clone(),
                                delivery: d,
                            });
                        }
                    }
                }
            }
            if b.calls && runs_body {
                let all = references.get(&func).map_or(&[][..], Vec::as_slice);
                for &entry in reach.own_sites(i, all, |m| &m.references) {
                    // A reference in a lambda the search does not start from stops nothing, so
                    // its place comes first, as for a call: it marks no entry.
                    let site = entry.1;
                    if reach.outside_root(i, site.span)
                        || !b.references.counts(site)
                        || b.stops_call(cx, site)
                    {
                        continue;
                    }
                    reach.note_calls(cx, b, (i, &func), entry, true);
                }
            }
            // The walks along the calls track the conditions of earlier stores only past a call
            // binding one object to several parameters, and only the walks for writes read them.
            let aliases = b.checks_writes()
                && (reach.edges[before.2..].iter()).any(|e| e.bc().passes_aliases());
            log.expand(
                facts_made() != before.0 || aliases,
                receiver_steps.taken() - before.1,
            );
            i += 1;
        }
        // The calls it cannot judge, once every followed call into each node is known: a call of
        // a parameter runs what they bind there.
        if b.report_unresolved {
            let bound = reach.bound_callables(cx, |arg| arg.handed || arg.is_none());
            // Calling a member of `None` raises before any function runs.
            let modules = reach.bound_callables(cx, |arg| arg.members_handed || arg.is_none());
            for (i, _) in bodies.iter().enumerate().filter(|(_, body)| **body) {
                let (func, before) = (reach.nodes[i].0.clone(), facts_made());
                reach.collect_unjudged(cx, b, i, &func, (bound[i], modules[i]));
                log.judged(i, before);
            }
        }
        // The classes the followed calls pass decide the accesses on untyped parameters under
        // every `unresolved` setting: the setting only adds the reports of what they leave open.
        let objects = reach.passed_classes(cx, b, &bodies);
        // A write constructs its receiver when every followed call passes a new object. Only the
        // judgments of writes read it.
        if b.allow_fresh && b.checks_writes() {
            let (routes, asked) = reach.param_routes(cx, b, &bodies, &objects);
            reach.param_routes = routes;
            asked.into_iter().for_each(|k| log.reads_inflow(k));
        }
        let mut entries = EntryWrites::default();
        if b.checks_writes() {
            for (i, _) in bodies.iter().enumerate().filter(|(_, body)| **body) {
                if reach.place[i] != Place::Process {
                    let (func, before) = (reach.nodes[i].0.clone(), facts_made());
                    reach.collect_untyped_writes(cx, b, (i, &func), &objects, &mut entries);
                    log.judged(i, before);
                }
            }
        }
        for (i, _) in bodies.iter().enumerate().filter(|(_, body)| **body) {
            let (func, before) = (reach.nodes[i].0.clone(), facts_made());
            let changes_here = reach.place[i] != Place::Process;
            if b.checks_writes() && changes_here {
                reach.collect_keyed_names(cx, i, &func);
                let all = sites.get(&func).map_or(&[][..], Vec::as_slice);
                let own = reach.own_sites(i, all, |m| &m.sites);
                if reach.collect_writes(cx, sites, b, (i, &func), own, &entries) {
                    log.reads_inflow(i);
                }
                reach.collect_name_writes(cx, b, i, &func);
            }
            if b.checks_reads() {
                reach.collect_untyped_reads(cx, b, (i, &func), &objects);
            }
            log.judged(i, before);
        }
        // The keyed writes and names are facts of the nodes that left them.
        let keys = reach.passed_keys(cx, b);
        reach.judge_keyed_writes(cx, b, &objects, &keys);
        // Within what is left of `receiver_steps`, the search with every state expanded spends
        // none of its budgets where this one spends none.
        let spent = receiver_steps.spent() || reach.walk_spent.get();
        if skipped.is_some_and(|charged| spent || !receiver_steps.fits(charged)) {
            return None;
        }
        if b.search_budget.is_none() && !spent {
            let taken = receiver_steps.taken() + skipped.unwrap_or(0);
            reach.keep_quiet(cx, b, &bodies, &log, taken);
        }
        Some(reach)
    }

    /// The most of `receiver_steps` the closure of node `i` takes, when an earlier search found
    /// its state quiet ([`Boundary::quiet`]). The start, and a node binding an initializer's
    /// `self`, which depends on the path to it, are always expanded.
    fn quiet_closure(&self, b: &Boundary, i: usize) -> Option<usize> {
        let quiet = b.quiet.borrow();
        if i == 0 || self.initializing[i].is_some() || quiet.is_empty() {
            return None;
        }
        quiet.get(&self.state(i)).copied()
    }

    fn state(&self, i: usize) -> ReachNode {
        let (func, facts, _) = &self.nodes[i];
        (
            func.clone(),
            *facts,
            self.place[i],
            self.receivers[i].clone(),
        )
    }

    /// Keep in [`Boundary::quiet`] the states of this search from which no fact for `b` is
    /// reachable, each with the most its closure takes of `receiver_steps`: what the whole search
    /// took with the most of the closures it skipped (`taken`), or the sum over the components of
    /// the closure, which counts a state the closure reaches on two ways twice, whichever is less.
    ///
    /// The facts are the nodes whose steps or judgments made one (`made`), the start, the nodes
    /// binding an initializer's `self`, and the nodes whose judgments read what the calls into
    /// them pass ([`Self::judges_by_inflow`]). A node with a call to a node a fact is reachable
    /// from is one too, so the steps and judgments of a quiet state, and of every state it
    /// reaches, depend on the state and the boundary alone: a later search meeting it expands it
    /// to the same quiet closure. The walks along the calls start at facts and go to callers.
    fn keep_quiet(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        bodies: &[bool],
        log: &NodeFacts,
        taken: usize,
    ) {
        let n = self.nodes.len();
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut callees: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in &self.edges {
            callers[e.to].push(e.from);
            callees[e.from].push(e.to);
        }
        // Unmetered: each node is visited once to find whether a fact is reachable from it, and
        // once for the steps of the closures.
        let budget = Budget::unmetered("eff_rules::Reach::keep_quiet");
        let mut live = vec![false; n];
        let reaching = |facts: Vec<usize>, live: &mut [bool]| {
            let next = |k: usize, out: &mut Vec<usize>| out.extend(&callers[k]);
            let _ = walk::reach(&budget, facts, next, |k| {
                if live[k] {
                    return walk::Visit::<()>::Prune;
                }
                live[k] = true;
                walk::Visit::Expand
            })
            .open_means(None);
        };
        let own = (0..n).filter(|&k| k == 0 || self.initializing[k].is_some() || log.made[k]);
        reaching(own.collect(), &mut live);
        // Tested only where no fact is reachable yet.
        let inflow = (0..n).filter(|&k| bodies[k] && !live[k] && self.judges_by_inflow(cx, b, k));
        reaching(inflow.collect(), &mut live);
        let sums = walk::Closure::new();
        let mut quiet = b.quiet.borrow_mut();
        for k in (1..n).filter(|&k| !live[k] && !log.skipped[k]) {
            // A state an earlier search kept keeps its bound.
            quiet.entry(self.state(k)).or_insert_with(|| {
                let steps = |x: usize| ClosureSteps(log.taken[x]);
                let next = |x: usize, out: &mut Vec<usize>| out.extend(&callees[x]);
                // Open, the steps of the whole search bound those of any closure.
                let most = (sums.ask(&budget, k, steps, next).map(|s| s.0)).open_means(taken);
                most.min(taken)
            });
        }
    }

    /// Whether a judgment at node `k`, which runs its body, depends on what the followed calls
    /// into it pass, not on its state alone: a write or read heki ties to no class (the classes
    /// the calls pass), a call heki cannot resolve that the node did not resolve on a receiver's
    /// class (the callables the calls bind), and a change of a parameter (what the scope's
    /// parameters hold there). The typed writes whose judgment reads the calls are noted where
    /// they are judged ([`NodeFacts::reads_inflow`]).
    fn judges_by_inflow(&self, cx: &CheckContext<'_>, b: &Boundary, k: usize) -> bool {
        let (func, facts, _) = &self.nodes[k];
        let summary = cx.index.summary(func);
        b.checks_writes() && summary.is_some_and(|s| !s.unresolved_write_sites.is_empty())
            || b.checks_reads() && summary.is_some_and(|s| !s.unresolved_access_sites.is_empty())
            || b.report_unresolved && self.makes_open_calls(cx, k, func)
            || b.mutates_params.is_some()
                && body_locals(cx, func, *facts).is_some_and(|l| l.mutates_params != 0)
    }

    /// Whether node `k` makes a call heki cannot resolve that it did not resolve on a
    /// receiver's class ([`Self::collect_unjudged`]).
    fn makes_open_calls(&self, cx: &CheckContext<'_>, k: usize, func: &FuncKey) -> bool {
        let path = cx.index.file_of(func).expect("summarized");
        let calls = cx.index.files[path].blind_calls_of(func);
        (calls.iter()).any(|c| {
            matches!(c.blind, heki_effect::Blind::Unresolved { .. })
                && !self.resolved_on_receiver(k, c)
        })
    }

    /// Whether node `i` resolved the blind call `call` on the class of its receiver
    /// ([`Self::parameter_methods`]).
    fn resolved_on_receiver(&self, i: usize, call: &BlindCall) -> bool {
        self.judged_members.contains(&(i, call.span))
    }

    /// A method on a parameter is resolved at its call inside the helper. Following it at
    /// the outer call would bypass any allowance on the route through the helper. Each blind
    /// call takes a step of `steps`, the search's budget for the classes it binds.
    fn parameter_methods(
        &mut self,
        cx: &CheckContext<'a>,
        (i, func): (usize, &FuncKey),
        methods: &ParameterMethods,
        steps: &Budget,
    ) -> Vec<(&'a Path, ReachedSite<'a>)> {
        let path = cx.index.file_of(func).expect("summarized");
        let calls = cx.index.files[path].blind_calls_of(func);
        let mut resolved = Vec::new();
        for (k, call) in calls.iter().enumerate() {
            if !steps.take(1) {
                break;
            }
            if let Ok(param) = u8::try_from(call.receiver_params.trailing_zeros())
                && let Some((class, exact)) = self.receivers[i].0.get(&param)
                && let Some(site) = methods.resolve(cx, (func, k, call), (class, *exact))
            {
                self.judged_members.insert((i, site.span));
                resolved.push((path, ReachedSite::Method(site)));
            }
        }
        resolved
    }

    /// Whether a fact of node `i` at `span` is outside the code the search starts from
    /// ([`RootCode`]): every lambda of a function shares one key, and so one summary, with the
    /// others, and the module body one with the class statements it runs. A call reaching that
    /// key is a node of its own, which runs all of it, as a call from any other function does.
    fn outside_root(&self, i: usize, span: Span) -> bool {
        i == 0
            && match (&self.root, self.module) {
                (RootCode::Lambdas(spans), _) => !within(spans, span),
                (RootCode::Owner(owner), Some(m)) => m.owners.owner_of(span) != *owner,
                _ => false,
            }
    }

    /// The code of one owner of a module's code node `i` stands for, at the start of a search
    /// from it, with the facts of the module's code.
    fn owner_at(&self, i: usize) -> Option<(&'a ModuleCode<'a>, u32)> {
        match (&self.root, self.module) {
            (RootCode::Owner(owner), Some(m)) if i == 0 => Some((m, *owner)),
            _ => None,
        }
    }

    /// The facts of node `i` among `all`, those of its function's summary (`own`: the same list
    /// of a module's code by owner, [`ModuleCode`]), that the search counts
    /// ([`Self::outside_root`]): at the start of a search from part of the code the summary
    /// holds, those of that code alone.
    fn facts<'r, T: Copy + 'r, I: IntoIterator<Item = T>>(
        &self,
        i: usize,
        own: impl FnOnce(&'r ModuleCode<'r>) -> &'r ByOwner<T>,
        all: I,
        span: impl Fn(T) -> Span,
    ) -> StartFacts<'r, T, I::IntoIter>
    where
        'a: 'r,
    {
        if let Some((m, owner)) = self.owner_at(i) {
            let facts = own(m).of(owner);
            m.owners.steps.take(facts.len());
            return StartFacts::Own(facts.iter().copied());
        }
        match &self.root {
            RootCode::Lambdas(spans) if i == 0 => {
                let held = all.into_iter().filter(|f| within(spans, span(*f)));
                StartFacts::Within(held.collect::<Vec<T>>().into_iter())
            }
            _ => StartFacts::All(all.into_iter()),
        }
    }

    /// [`Self::facts`] of the call sites `all` of node `i`, which the search walks in order
    /// (`own`: [`ModuleCode::sites`] or [`ModuleCode::references`]). The sites of lambdas the
    /// search does not start from are all there: the search skips them where it walks them.
    fn own_sites<'s>(
        &self,
        i: usize,
        all: &'s [(&'a Path, &'a CallSite)],
        own: impl FnOnce(&'a ModuleCode<'a>) -> &'a ByOwner<(&'a Path, &'a CallSite)>,
    ) -> &'s [(&'a Path, &'a CallSite)]
    where
        'a: 's,
    {
        let Some((m, owner)) = self.owner_at(i) else {
            return all;
        };
        let sites = own(m).of(owner);
        m.owners.steps.take(sites.len());
        sites
    }

    fn owner_name(&self, i: usize) -> Option<&'a FuncKey> {
        self.owner_at(i)
            .map(|(m, owner)| &m.owners.keys[owner as usize])
    }

    /// The name of node `i`'s function in what the search reports: at the start of a search
    /// from the code of a class statement, the class.
    fn name_of<'k>(&self, i: usize, func: &'k FuncKey) -> &'k FuncKey
    where
        'a: 'k,
    {
        self.owner_name(i).unwrap_or(func)
    }

    /// The parameters of node `i`'s function that hold an initializer's own `self`
    /// ([`initializes_own_self`]), with that initializer's node: its own `self` when it is an
    /// initializer, else what the path to it binds to one.
    fn initialized_by(&self, cx: &CheckContext<'_>, i: usize) -> Option<(usize, u64)> {
        let func = &self.nodes[i].0;
        // Of an object that may be its `self`.
        if (cx.index.summary(func)).is_some_and(|s| initializes_own_self(func, s, 1)) {
            Some((i, 1))
        } else {
            self.initializing[i]
        }
    }

    /// The node of `node` that the path through node `parent` (with `hops`) reaches, binding
    /// `initializing` ([`initializing_at`]). A function has at most two nodes in this process
    /// and two in each other place ([`Self::place`]): one binding no initializer's `self`, and one
    /// binding the parameters of the first path that binds some. A later path binding others
    /// takes the second node when its parameters include all of that node's, else the first:
    /// either way the path judges no access as initialization that its own parameters do not
    /// make one.
    fn node(
        &mut self,
        index: &mut NodeIndex,
        node: ReachNode,
        initializing: Option<(usize, u64)>,
        parent: (usize, Vec<CallHop>),
    ) -> usize {
        if let Some((_, held)) = initializing {
            match index.initializing.get(&node) {
                Some(&j) if self.initializing[j].is_some_and(|(_, h)| h & !held == 0) => {
                    return j;
                }
                Some(_) => {}
                None => {
                    let j = self.push(node.clone(), initializing, parent);
                    index.initializing.insert(node, j);
                    return j;
                }
            }
        }
        if let Some(&j) = index.plain.get(&node) {
            return j;
        }
        let j = self.push(node.clone(), None, parent);
        index.plain.insert(node, j);
        j
    }

    fn push(
        &mut self,
        (func, facts, place, receivers): ReachNode,
        initializing: Option<(usize, u64)>,
        parent: (usize, Vec<CallHop>),
    ) -> usize {
        self.nodes.push((func, facts, Some(parent)));
        self.initializing.push(initializing);
        self.place.push(place);
        self.receivers.push(receivers);
        self.nodes.len() - 1
    }

    /// A class's own initialization ([`initializes_itself`], for a target's class `family`):
    /// node `i` is an initializer accessing what may be its own `self` (`obj_params`), or the
    /// object may be a parameter the path to node `i` binds to an initializer's `self`.
    fn initializes(
        &self,
        cx: &CheckContext<'_>,
        i: usize,
        family: &FxHashSet<String>,
        obj_params: u64,
    ) -> bool {
        initializes_itself(cx, &self.nodes[i].0, family, obj_params)
            || self.initializing[i].is_some_and(|(init, held)| {
                obj_params & held != 0 && initializes_itself(cx, &self.nodes[init].0, family, 1)
            })
    }

    /// Note the `forbid-calls` groups `site` of node `i` (function `func`, in `path`) calls, or
    /// hands on (`reference`).
    fn note_calls(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        (path, site): (&Path, &CallSite),
        reference: bool,
    ) {
        let caller = self.name_of(i, func).clone();
        for group in b.forbid_calls.called(cx.decls, site) {
            let nodes = &self.nodes;
            let called = called_members(&b.forbid_calls, &group, site);
            let id = (func.fqn(), site.span);
            let found = note(&mut self.calls, group, id.clone(), || {
                let mut chain = chain_to(nodes, i);
                chain.push(CallHop {
                    caller: caller.clone(),
                    callee: site_callee(site),
                    span: site.span,
                    path: path.to_path_buf(),
                });
                (chain, site.span, call_verb(site, reference))
            });
            found.called.insert(id, called);
        }
    }

    /// Writes node `i` performs: its own writes, and `IndirectHelper` writes created at its own
    /// call sites (a helper whose effects count mutating the field it is handed). Writes
    /// propagated from callees are left to the callees' own nodes, and an item write keyed by a
    /// parameter to the calls the search follows ([`Self::judge_keyed_writes`]). A write is
    /// forbidden when it matches `forbid-writes` and `allow-writes` does not name it. Returns
    /// whether it judged a helper's write.
    fn collect_writes(
        &mut self,
        cx: &CheckContext<'_>,
        sites: &SitesByCaller<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        own: &[(&Path, &CallSite)],
        entries: &EntryWrites,
    ) -> bool {
        debug_assert!(
            cx.index.propagates_typed_writes(),
            "`typed_writes` decides for EFF201"
        );
        let mut helpers = false;
        let all = (cx.index.summary(func).into_iter()).flat_map(|s| &s.typed_field_write_sites);
        for w in self.facts(i, |m| &m.field_writes, all, |w| w.place.span) {
            let route = match self.handed(i, &w.construction) {
                Some(Handed::NoWitness) => continue,
                Some(Handed::OtherBy(from, state)) => Some((Rc::clone(from), *state)),
                Some(Handed::Other) | None => None,
            };
            let extra = match (w.via_chain.as_slice(), w.kind) {
                // A copy of a callee's item write with the key a call passes stands for routes
                // the search follows itself, through allowed callees too.
                _ if w.passed => continue,
                ([], _) => {
                    if matches!(w.key_from, EntryKey::Param(_)) {
                        count_fact();
                        self.keyed_writes.push(KeyedWrite {
                            node: i,
                            site: w.clone(),
                            receiver: None,
                        });
                        continue;
                    }
                    Vec::new()
                }
                ([_] | [_, _], kind) if kind.through_helper() => {
                    if !self.judges_typed_write(cx, b, i, w) {
                        continue;
                    }
                    // Whether the helper changes the field reads the writes the search judges
                    // as entries, in other nodes.
                    helpers = true;
                    // A helper of the scopes counts too: it cannot see the type of the field it
                    // is handed, so the function handing it over reports the write. The helper's
                    // summary also holds what its callees change, so the write counts only when
                    // the helper changes the argument outside `allow-calls`.
                    if changes_through_helper(cx, (sites, own), w, b, entries, None) {
                        heki_effect::owned_chain(&w.via_chain)
                    } else {
                        // Without the allowances, the entries refusing the helper or its callees
                        // on the way to the change allowed the write.
                        if let Some(bare) = b.bare.as_deref() {
                            let refused = RefCell::new(Vec::new());
                            let past = Some((b, &refused));
                            if changes_through_helper(cx, (sites, own), w, bare, entries, past) {
                                refused.borrow().iter().for_each(|k| b.mark_callee(k));
                            }
                        }
                        continue;
                    }
                }
                _ => continue,
            };
            self.judge_write(cx, b, i, w, None, &|nodes, edges| {
                let mut chain = route.as_ref().map_or_else(
                    || chain_to(nodes, i),
                    |(from, state)| route_of(nodes, edges, from, *state),
                );
                chain.extend(extra.iter().cloned());
                chain
            });
        }
        helpers
    }

    /// Whether [`Self::collect_writes`] judges the typed write `w` of node `i`: its own write or
    /// a helper's write of what it hands the helper, whose target an entry names, alone or as the
    /// container of an entry, and its own item write keyed by a parameter, judged under each key
    /// the calls pass ([`Self::judge_keyed_writes`]).
    fn judges_typed_write(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        w: &TypedFieldWriteSite,
    ) -> bool {
        let own = match (w.via_chain.as_slice(), w.kind) {
            // A copy of a callee's item write with the key a call passes stands for routes the
            // search follows itself, through allowed callees too.
            _ if w.passed => return false,
            ([], _) => true,
            ([_] | [_, _], kind) if kind.through_helper() => false,
            _ => return false,
        };
        // A helper's write of the attribute alone cannot hit a target naming only an entry: the
        // helper's own site judges that one.
        own && matches!(w.key_from, EntryKey::Param(_))
            || !self.write_buckets(cx, b, i, w, &[]).is_empty()
    }

    /// What the followed calls into node `i` hand the parameter whose object a write of its
    /// function constructs when it is new (`Construction::Param`; `None` for any other write, or
    /// with `fresh-objects = "report"`).
    fn handed(&self, i: usize, construction: &Construction) -> Option<&Handed> {
        match construction {
            Construction::Param { param, own, cond } => {
                self.param_routes.get(&(i, *param, *own, cond.clone()))
            }
            _ => None,
        }
    }

    /// [`Handed`] for every parameter whose object the function of a node running its body
    /// (`bodies`) writes, a write constructing it when it is new (`Construction::Param`): the
    /// writes heki ties to no class, and the typed writes `collect_writes` judges. Also the nodes
    /// it asks for a typed write of.
    fn param_routes(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        bodies: &[bool],
        objects: &PassedValues<PassedObject>,
    ) -> (ParameterRoutes, Vec<usize>) {
        let mut wanted: [Vec<ParameterWrite>; 2] = [Vec::new(), Vec::new()];
        let mut asked = Vec::new();
        for (i, (func, _, _)) in self.nodes.iter().enumerate() {
            let Some(s) = cx.index.summary(func).filter(|_| bodies[i]) else {
                continue;
            };
            let typed = self.facts(
                i,
                |m| &m.field_writes,
                &s.typed_field_write_sites,
                |w| w.place.span,
            );
            let unresolved = self.facts(
                i,
                |m| &m.unresolved_writes,
                &s.unresolved_write_sites,
                |w| w.span,
            );
            // Use each receiver's own route when available. If the class walk spent its
            // budget, the calls may still agree that they all pass a new object.
            let unresolved = unresolved.filter(|w| {
                !matches!(w.what, Unresolved::Receiver(_))
                    || passed_objects(objects, i, w.obj_params, Some(&w.construction)).is_none()
            });
            let routed = |c: &&Construction| matches!(c, Construction::Param { .. });
            let judged = |w: &&TypedFieldWriteSite| {
                routed(&&w.construction) && self.judges_typed_write(cx, b, i, w)
            };
            let typed: Vec<_> = typed.filter(judged).map(|w| &w.construction).collect();
            if !typed.is_empty() {
                asked.push(i);
            }
            let unresolved = unresolved.map(|w| &w.construction).filter(routed);
            for construction in typed.into_iter().chain(unresolved) {
                if let Construction::Param { param, own, cond } = construction {
                    wanted[usize::from(*own)].push((i, *param, cond.clone()));
                }
            }
        }
        let mut out = FxHashMap::default();
        for (own, mut wanted) in [false, true].into_iter().zip(wanted) {
            wanted.sort_unstable();
            wanted.dedup();
            for ((i, p, cond), handed) in self.handed_objects(cx, wanted, own) {
                out.insert((i, p, own, cond), handed);
            }
        }
        (out, asked)
    }

    /// Note whether the walk with `budget` spent it ([`Self::walk_spent`]).
    fn note_spent(&self, budget: &Budget) {
        self.walk_spent.set(self.walk_spent.get() | budget.spent());
    }

    fn incoming_calls(&self) -> (Vec<Vec<usize>>, EarlierStores) {
        let mut into: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        let mut aliases = false;
        for (e, edge) in self.edges.iter().enumerate() {
            into[edge.to].push(e);
            aliases |= edge.bc().passes_aliases();
        }
        (into, EarlierStores::new(aliases))
    }

    /// [`Handed`] for each `(node, parameter)` of `wanted` (`own`: the writes change a container
    /// in place, which a shallow copy shares with its original): whether each followed call
    /// hands it a new object nothing kept, as summary propagation decides it for the writes a
    /// callee hands its callers ([`heki_effect::ProjectIndex::construction_at_call`]), or the
    /// parameter of its caller, which the calls into the caller hand in turn, up to the scope
    /// function, whose parameters hold the caller's objects.
    fn handed_objects(
        &self,
        cx: &CheckContext<'_>,
        wanted: Vec<ParameterWrite>,
        own: bool,
    ) -> Vec<(ParameterWrite, Handed)> {
        if wanted.is_empty() {
            return Vec::new();
        }
        let (into, mut stores) = self.incoming_calls();
        let start: Vec<_> = wanted
            .iter()
            .map(|(j, p, cond)| (*j, *p, stores.intern(cond)))
            .collect();
        let mut below: FxHashMap<RouteState, Vec<(RouteState, usize)>> = FxHashMap::default();
        let mut from: FxHashMap<RouteState, RouteStep> = FxHashMap::default();
        let mut parent: BTreeMap<RouteState, Option<RouteState>> = BTreeMap::new();
        let budget = Budget::unmetered("eff_rules::Reach::handed_objects");
        let extra = Budget::of_graph(
            "eff_rules::Reach::earlier_stores",
            self.edges.len() + start.len(),
        );
        let mut up = |state @ (j, p, id): RouteState, out: &mut Vec<RouteState>| {
            if j == 0 {
                from.insert(state, RouteStep::ScopeParam);
                parent.insert(state, None);
                return;
            }
            // Retained sets can change on every trip around a call cycle. An unchecked
            // route supplies no witness, even when it is the node's first incoming call.
            if id != 0 && !extra.take(1 + into[j].len()) {
                return;
            }
            for (position, &e) in into[j].iter().enumerate() {
                let edge = &self.edges[e];
                let above = match edge.construction(cx, p, own, &stores.conditions[id]) {
                    Construction::Yes => continue,
                    Construction::Param { param, cond, .. } => {
                        let caller = (edge.from, param, stores.intern(&cond));
                        below.entry(caller).or_default().push((state, e));
                        out.push(caller);
                        Some(caller)
                    }
                    _ => {
                        from.entry(state).or_insert(RouteStep::Passed(e));
                        None
                    }
                };
                if position == 0 {
                    parent.insert(state, above);
                }
            }
        };
        let _ = walk::reach(&budget, start.iter().copied(), &mut up, |_| {
            walk::Visit::<()>::Expand
        })
        .open_means(None);

        // From calls handing over an object that is not new, follow the recorded
        // substitutions down, breadth first, to obtain one route to each write.
        let mut starts: Vec<_> = from.keys().copied().collect();
        starts.sort_unstable();
        let mut down = |state: RouteState, out: &mut Vec<RouteState>| {
            for &(next, e) in below.get(&state).into_iter().flatten() {
                from.entry(next).or_insert(RouteStep::HandedOn(state, e));
                out.push(next);
            }
        };
        let _ =
            walk::reach_breadth_first(&budget, starts, &mut down, |_| walk::Visit::<()>::Expand)
                .open_means(None);
        // A node was discovered through its first incoming call, so its parent has a
        // smaller index. Decide that route once per state in discovery order.
        let mut on_parent_route = FxHashSet::default();
        for (state, above) in parent {
            if above.is_none_or(|above| on_parent_route.contains(&above)) {
                on_parent_route.insert(state);
            }
        }
        self.note_spent(&extra);
        let from = Rc::new(from);
        wanted
            .into_iter()
            .zip(start)
            .map(|(write, state)| {
                let handed = if !from.contains_key(&state) {
                    Handed::NoWitness
                } else if on_parent_route.contains(&state) {
                    Handed::Other
                } else {
                    Handed::OtherBy(Rc::clone(&from), state)
                };
                (write, handed)
            })
            .collect()
    }

    /// Record the write `w` of node `i` under each bucket the boundary `b` forbids it by,
    /// reached through the hops `chain` builds from the nodes. An item write whose key heki
    /// cannot tell ([`EntryKey::Unknown`]) may write an entry the boundary names.
    fn judge_write(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        w: &TypedFieldWriteSite,
        length: Option<usize>,
        chain: Chain<'_, 'a>,
    ) {
        if b.allowances.allow_writes.iter().any(|a| a.matches_write(w)) {
            if b.marks.writes.is_on()
                && !(b.allow_fresh && w.construction == Construction::Yes)
                && !self.write_buckets(cx, b, i, w, &[]).is_empty()
            {
                let allowing = (b.allowances.allow_writes.iter().enumerate())
                    .filter(|(_, a)| a.matches_write(w));
                allowing.for_each(|(position, _)| b.marks.writes.set(position));
            }
            return;
        }
        if b.allow_fresh && w.construction == Construction::Yes {
            return;
        }
        let buckets = self.write_buckets(cx, b, i, w, &b.allowances.allow_writes);
        let (nodes, edges) = (&self.nodes, &self.edges);
        for (bucket, entry) in buckets {
            if let Some(len) = length
                && let Some(found) = self.writes.get_mut(&bucket)
                && len < found.chain.len()
            {
                found.chain = chain(nodes, edges);
                found.span = w.place.span;
                found.kind = w.kind.describe();
                found.entry = entry;
            }
            let found = note(
                &mut self.writes,
                bucket,
                (nodes[i].0.fqn(), w.place.span),
                || (chain(nodes, edges), w.place.span, w.kind.describe()),
            );
            found.entry = found.entry.or(entry);
        }
    }

    /// The buckets the boundary `b` forbids the write `w` of node `i` by, each with the entry
    /// it matched when the bucket does not tell it; `allow_writes` allows the whole containers
    /// of the item writes ([`Boundary::names_entries_of`]).
    fn write_buckets(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        w: &TypedFieldWriteSite,
        allow_writes: &[ContractTarget],
    ) -> Vec<(WriteBucket, Option<(&'static str, usize)>)> {
        // A class's own initialization (constructing a fresh object) is not a write.
        let own_init = |t: &ContractTarget| self.initializes(cx, i, &t.classes, w.obj_params);
        let mut buckets: Vec<(WriteBucket, Option<(&'static str, usize)>)> = Vec::new();
        let function = &self.nodes[i].0;
        // Named as the attribution charges the write.
        let (charged, forbidden) = write_hits(cx, function, &b.forbid_writes, w);
        // A change of a container another object holds too is no initialization of that object.
        let mut forbidden = forbidden.into_iter();
        if let Some((position, t, through)) =
            forbidden.find(|(_, t, s)| s.is_some() || !own_init(t))
        {
            let (class, attr) = hit_member(t, &charged, through);
            let text = forbidden_text(t, class, attr);
            buckets.push((
                WriteBucket::Forbidden(text),
                Some(("forbid-writes", position)),
            ));
        }
        if buckets.is_empty()
            && w.key_from == EntryKey::Unknown
            && let Some((container, entry)) = b.names_entries_of(w, &own_init, allow_writes)
        {
            buckets.push((WriteBucket::UnresolvedKey(container), Some(entry)));
        }
        buckets
    }

    /// The keys the followed calls pass to the parameters the deferred writes and names are
    /// keyed by ([`Self::judge_keyed_writes`]), each with the object the same calls pass to the
    /// parameter the write or name is on ([`passed_object`]). The walk follows the two parameters
    /// together: a call fixing one side while it passes the other on as its caller's parameter (a
    /// helper storing a literal key on its own parameter) leaves the other side to its callers,
    /// and two calls passing one key beside different objects stay apart.
    fn passed_keys(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
    ) -> PassedValues<KeyedObject, PairSlots> {
        if self.keyed_writes.is_empty() && self.keyed_names.is_empty() {
            return PassedValues::default();
        }
        let prior = |construction: &Construction| match construction {
            Construction::Param { cond, .. } => cond.clone(),
            _ => NewCond::default(),
        };
        let writes = (self.keyed_writes.iter())
            .filter_map(|w| Some((w.node, w.slots()?, prior(&w.site.construction))));
        let names = (self.keyed_names.iter()).map(|(i, p, w)| {
            let slots = (Some(*p), object_param(w.obj_params));
            (*i, slots, prior(&w.construction))
        });
        let wanted: Vec<_> = writes.chain(names).collect();
        // A scope can pass many keys down one chain. Charge the work to its
        // nodes and argument bindings, which a full and a single-file check share.
        let bindings: usize = self
            .edges
            .iter()
            .map(|edge| 1 + edge.bc().params.len())
            .sum();
        let budget = Budget::of_graph(
            "eff_rules::Reach::passed_keys",
            self.nodes.len() + bindings + wanted.len(),
        );
        // The key a call passes to parameter `p`, or the caller's parameter it passes on.
        let key_at = |edge: &Followed<'a>, p: u8| match edge.bc().passed_key(p) {
            (None, EntryKey::Param(q)) => Err(q),
            (key, _) => Ok(key),
        };
        let passes = |edge: &Followed<'a>, (k, o): PairSlots, prior: &NewCond| {
            let key = k.map_or(Ok(None), |p| key_at(edge, p));
            let (object_above, cond, objects) =
                match o.map(|p| passed_object(cx, b, edge, p, prior)) {
                    Some(Passes::Param(q, cond)) => (Some(q), cond, Vec::new()),
                    Some(Passes::Values(objects)) => (None, NewCond::default(), objects),
                    None => (None, NewCond::default(), vec![None]),
                };
            match key {
                // A side fixed below is filled in on the way back down (`forward`).
                Ok(key) if object_above.is_none() => {
                    let pair = |object| {
                        Some(KeyedObject {
                            key: key.clone(),
                            object,
                        })
                    };
                    Passes::Values(objects.into_iter().map(pair).collect())
                }
                key => Passes::Param((key.err(), object_above), cond),
            }
        };
        let forward = |edge: &Followed<'a>,
                       (k, o): PairSlots,
                       prior: &NewCond,
                       value: Option<&KeyedObject>| {
            let (key, object) = match value {
                Some(KeyedObject { key, object }) => (key.clone(), object.clone()),
                None => (None, None),
            };
            // The call fixes each side its callee holds as a parameter and does not pass on.
            let key = match k.map(|p| key_at(edge, p)) {
                Some(Ok(fixed)) => fixed,
                _ => key,
            };
            let objects = match o.map(|p| (p, passed_object(cx, b, edge, p, prior))) {
                Some((_, Passes::Values(objects))) => objects,
                Some((p, Passes::Param(..))) => {
                    forwarded_objects(cx, b, edge, p, prior, object.as_ref())
                }
                None => vec![object],
            };
            let pair = |object| {
                Some(KeyedObject {
                    key: key.clone(),
                    object,
                })
            };
            objects.into_iter().map(pair).collect::<Vec<_>>()
        };
        let pairs = self.passed_values(&wanted, &budget, passes, forward);
        self.note_spent(&budget);
        pairs
    }

    /// Judge the deferred writes and names under each key their calls pass beside an object the
    /// write does not construct and that may be of the write's class (`keys`), or under the
    /// literal key the helper uses on an object passed by the caller. A write heki ties to a
    /// class only on one route of `objects` takes the keys passed beside that route's object.
    fn judge_keyed_writes(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        objects: &PassedValues<PassedObject>,
        keys: &PassedValues<KeyedObject, PairSlots>,
    ) {
        let key_of = |pair: &Option<KeyedObject>| pair.as_ref().and_then(|p| p.key.clone());
        let built = |pair: &Option<KeyedObject>, construction: &Construction| {
            let object = pair.as_ref().and_then(|p| p.object.as_ref());
            object.is_some_and(|object| constructs(object, construction))
        };
        // The site of one member of a union annotation writes only an object of that member.
        let held_as = |pair: &Option<KeyedObject>, class: &str| {
            let object = pair.as_ref().and_then(|p| p.object.as_ref());
            object.is_none_or(|object| object.may_be(cx.decls, &b.families, class))
        };
        for (i, p, w) in std::mem::take(&mut self.keyed_names) {
            let slots = (Some(p), object_param(w.obj_params));
            let routes = keys.get(i, slots, Some(&w.construction));
            if routes.is_empty() && b.report_unresolved {
                let func = self.nodes[i].0.clone();
                self.judge_unjudged_write(cx, i, &func, &w, b, None);
            }
            let class = match &w.what {
                Unresolved::Name(class) | Unresolved::Existing(class) => Some(class.as_str()),
                _ => None,
            };
            for &(ref pair, state, length) in routes {
                if built(pair, &w.construction) || class.is_some_and(|c| !held_as(pair, c)) {
                    continue;
                }
                let chain = |nodes: &Nodes, edges: &[Followed<'a>]| keys.route(nodes, edges, state);
                let name = key_of(pair);
                self.judge_keyed_name(cx, b, i, &w, name.as_deref(), (length, &chain));
            }
        }
        for write in std::mem::take(&mut self.keyed_writes) {
            let i = write.node;
            let pairs =
                (write.slots()).map(|slots| keys.get(i, slots, Some(&write.site.construction)));
            let mut site = write.site;
            let literal = site.key.take();
            let (construction, class) = (site.construction.clone(), site.class_qualname.clone());
            let mut judge = |key: Option<String>, len, chain: Chain<'_, 'a>| {
                site.key_from = if key.is_some() {
                    EntryKey::Written
                } else {
                    EntryKey::Unknown
                };
                site.key = key;
                self.judge_write(cx, b, i, &site, len, chain);
            };
            let (receiver, pairs) = match (write.receiver, pairs) {
                (Some((_, state, length)), None) => {
                    judge(literal, Some(length), &|nodes, edges| {
                        objects.route(nodes, edges, state)
                    });
                    continue;
                }
                (receiver, pairs) => (receiver, pairs.unwrap_or_default()),
            };
            // A write tied to a class on one route takes the keys passed beside its object.
            let mut paired = (pairs.iter())
                .filter(|(pair, ..)| {
                    let object = pair.as_ref().and_then(|p| p.object.as_ref());
                    receiver
                        .as_ref()
                        .is_none_or(|(passed, ..)| object == Some(passed))
                })
                .peekable();
            // Without a pair, as when the walk spent its budget, the store is under a key heki
            // cannot tell.
            if paired.peek().is_none() {
                let route = receiver.as_ref().map(|&(_, state, length)| (state, length));
                judge(None, route.map(|(_, length)| length), &|nodes, edges| {
                    route.map_or_else(
                        || chain_to(nodes, i),
                        |(state, _)| objects.route(nodes, edges, state),
                    )
                });
            }
            for &(ref pair, state, length) in
                paired.filter(|(pair, ..)| !built(pair, &construction) && held_as(pair, &class))
            {
                judge(key_of(pair), Some(length), &|nodes, edges| {
                    keys.route(nodes, edges, state)
                });
            }
        }
    }

    /// Judge the write `w` of node `i` under the name `name` a route `chain` passes it: a write
    /// of that attribute of the instance's class, or on an object of unknown class; one heki
    /// cannot tell stays a write under a name computed at run time.
    fn judge_keyed_name<'c>(
        &mut self,
        cx: &CheckContext<'c>,
        b: &Boundary,
        i: usize,
        w: &UnresolvedWriteSite,
        name: Option<&str>,
        (length, chain): (usize, Chain<'_, 'a>),
    ) {
        let func = self.nodes[i].0.clone();
        let (Some(name), what) = (name, &w.what) else {
            if b.report_unresolved {
                self.judge_unjudged_write(cx, i, &func, w, b, Some(chain));
            }
            return;
        };
        match what {
            Unresolved::Name(class) | Unresolved::Existing(class) if b.checks_writes() => {
                let path = cx
                    .index
                    .file_of(&func)
                    .expect("a node's function is summarized");
                let site = TypedFieldWriteSite {
                    class_qualname: class.clone(),
                    attr: name.to_owned(),
                    kind: w.kind,
                    place: heki_ast::Place::new(path, w.span),
                    obj_params: w.obj_params,
                    fresh: false,
                    key: None,
                    construction: w.construction.clone(),
                    contexts: 0,
                    via_chain: Vec::new(),
                    through_protocol: false,
                    key_from: EntryKey::Written,
                    passed: false,
                };
                self.judge_write(cx, b, i, &site, Some(length), chain);
            }
            Unresolved::Anything if b.report_unresolved => {
                let named = UnresolvedWriteSite {
                    what: Unresolved::Receiver(name.to_owned()),
                    name_param: None,
                    ..w.clone()
                };
                self.judge_unjudged_write(cx, i, &func, &named, b, Some(chain));
            }
            _ => {}
        }
    }

    /// What the followed calls pass to the parameters of the nodes running their bodies
    /// (`bodies`) whose objects their functions read or write an attribute of without heki
    /// tying them to a class, where the boundary names the attribute: the classes of each
    /// call's argument where the callee does not type the parameter
    /// ([`EffectSummary::untyped_param_classes`]), the one tie a write through such a
    /// parameter is the caller's `IndirectHelper` write by.
    fn passed_classes(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        bodies: &[bool],
    ) -> PassedValues<PassedObject> {
        let mut wanted = Vec::new();
        for (i, (func, _, _)) in self.nodes.iter().enumerate() {
            let Some(s) = cx.index.summary(func).filter(|_| bodies[i]) else {
                continue;
            };
            let all = &s.unresolved_write_sites;
            let writes = (self.facts(i, |m| &m.unresolved_writes, all, |w| w.span))
                .filter(|w| matches!(w.what, Unresolved::Receiver(_)) && w.name_param.is_none())
                .filter(|w| !b.writes_unresolved(cx, w).is_empty()
                    || b.checks_writes() && w.entry.is_some()
                    && matches!(&w.what, Unresolved::Receiver(attr) if cx.decls.names_property(attr)))
                .map(|w| (w.obj_params, match &w.construction {
                    Construction::Param { cond, .. } => cond.clone(),
                    _ => NewCond::default(),
                }));
            let all = &s.unresolved_access_sites;
            let reads = (self.facts(i, |m| &m.unresolved_accesses, all, |a| a.span))
                .filter(|a| matches!(a.access, Access::Read(_)))
                .filter(|a| b.checks_reads() && !b.reads_on_unknown(&a.name).is_empty())
                .map(|a| (a.obj_params, NewCond::default()));
            for (obj, cond) in writes.chain(reads).filter(|(obj, _)| *obj != 0) {
                wanted.extend(u8::try_from(obj.trailing_zeros()).map(|p| (i, p, cond)));
            }
        }
        // Bound the product of the classes entering the same parameter and the calls
        // forwarding it. Each scope has the same graph in a project and a single-file check.
        let budget = Budget::of_graph(
            "eff_rules::Reach::passed_classes",
            self.nodes.len() + self.edges.len() + wanted.len(),
        );
        let objects = self.passed_values(
            &wanted,
            &budget,
            |edge, p, prior| passed_object(cx, b, edge, p, prior),
            |edge, p, prior, value| forwarded_objects(cx, b, edge, p, prior, value),
        );
        self.note_spent(&budget);
        objects
    }

    /// The values the followed calls pass to slot `p` (a parameter, or the parameters a walk of
    /// pairs follows) of node `j`, for each `(j, p)` of `wanted`, as `passes` tells them by call
    /// and callee slot: values of its own, or the caller's slot, which the calls into the caller
    /// pass in turn. `forward` can bind one incoming value to several at a call it crosses (the
    /// classes of a typed relay). `None` stands for a value heki cannot tell, also what a
    /// parameter of the scope function holds. Each comes with the hops of a followed route from
    /// the scope function passing it on to `j`, one of the fewest calls handing it on. `budget`
    /// is spent by the walks.
    fn passed_values<V, P, F>(
        &self,
        wanted: &[(usize, P, NewCond)],
        budget: &Budget,
        passes: impl Fn(&Followed<'a>, P, &NewCond) -> Passes<V, P>,
        forward: impl Fn(&Followed<'a>, P, &NewCond, Option<&V>) -> F,
    ) -> PassedValues<V, P>
    where
        V: Clone + Eq + std::hash::Hash,
        P: Copy + Eq + Ord + std::hash::Hash,
        F: IntoIterator<Item = Option<V>>,
    {
        if wanted.is_empty() {
            return PassedValues::default();
        }
        let (into, mut stores) = self.incoming_calls();
        let mut uses = FxHashMap::default();
        let mut queries = Vec::new();
        for (j, p, cond) in wanted {
            let state = (*j, *p, stores.intern(cond));
            *uses.entry(state).or_insert(0) += 1;
            queries.push(state);
        }

        // A class can arrive with different stores preceding two writes. Keep both
        // routes until each call has decided which stores refer to the same object.
        let mut values = Vec::new();
        let mut value_ids = FxHashMap::default();
        let mut intern = |values: &mut Vec<(usize, Option<V>)>, id, value| {
            *value_ids.entry((id, value)).or_insert_with_key(|v| {
                values.push(v.clone());
                values.len() - 1
            })
        };
        // Nodes are in parent-first order, each at the depth of its route from the scope.
        let mut depths = Vec::with_capacity(self.nodes.len());
        for (_, _, parent) in &self.nodes {
            let depth = parent
                .as_ref()
                .map_or(0, |(j, hops)| depths[*j] + hops.len());
            depths.push(depth);
        }
        let hops = |e: usize| 1 + usize::from(self.edges[e].delivery.via.is_some());
        // Every route a value enters the walk down by, with its length: a state may be passed a
        // value by several calls, and the walk down may hand it the same value on.
        let mut seeds = Vec::new();
        let mut below: FxHashMap<RouteState<P>, Vec<(RouteState<P>, usize)>> = FxHashMap::default();
        let mut up = |state @ (j, p, id): RouteState<P>, out: &mut Vec<RouteState<P>>| {
            if j == 0 {
                let value = intern(&mut values, id, None);
                seeds.push((0, (j, p, value), RouteStep::ScopeParam));
            }
            for &e in into[j].iter().take_while(|_| budget.take(1)) {
                let edge = &self.edges[e];
                match passes(edge, p, &stores.conditions[id]) {
                    Passes::Param(q, cond) => {
                        let caller = (edge.from, q, stores.intern(&cond));
                        below.entry(caller).or_default().push((state, e));
                        out.push(caller);
                    }
                    Passes::Values(passed) => {
                        for value in passed {
                            let value = intern(&mut values, id, value);
                            let length = depths[edge.from] + hops(e);
                            seeds.push((length, (j, p, value), RouteStep::Passed(e)));
                        }
                    }
                }
            }
        };
        let _ =
            walk::reach(budget, queries, &mut up, |_| walk::Visit::<()>::Expand).open_means(None);
        // The walk down is breadth first, one step per hop, and keeps the first route it lists a
        // state by. Each seed enters it when the walk reaches the seed's length, so that first
        // route is one of the fewest calls, whether a call passes the value or hands it on.
        seeds.sort_by_key(|&(length, state, _)| (length, state));
        let longest = seeds.last().map_or(0, |&(length, ..)| length);
        let mut seeds = seeds.into_iter().peekable();
        let mut from = FxHashMap::default();
        let mut halfway = FxHashMap::default();
        let mut down = |step: DownStep<P>, out: &mut Vec<DownStep<P>>| match step {
            DownStep::Length(length) => {
                if length < longest {
                    out.push(DownStep::Length(length + 1));
                }
                while let Some((_, state, first)) = seeds.next_if(|&(l, ..)| l == length) {
                    from.entry(state).or_insert(first);
                    out.push(DownStep::At(state));
                }
            }
            DownStep::Halfway(next) => {
                from.entry(next).or_insert(halfway[&next]);
                out.push(DownStep::At(next));
            }
            DownStep::At(state @ (j, p, value)) => {
                let query = (j, p, values[value].0);
                let calls = below.get(&query).into_iter().flatten();
                for &((to, r, id), e) in calls.take_while(|_| budget.take(1)) {
                    let passed = forward(
                        &self.edges[e],
                        r,
                        &stores.conditions[id],
                        values[value].1.as_ref(),
                    );
                    for forwarded in passed.into_iter().take_while(|_| budget.take(1)) {
                        let next = (to, r, intern(&mut values, id, forwarded));
                        let handed = RouteStep::HandedOn(state, e);
                        if hops(e) == 1 {
                            from.entry(next).or_insert(handed);
                            out.push(DownStep::At(next));
                        } else {
                            halfway.entry(next).or_insert(handed);
                            out.push(DownStep::Halfway(next));
                        }
                    }
                }
            }
        };
        let mut reached: Vec<RouteState<P>> = Vec::new();
        let start = [DownStep::Length(0)];
        let _ = walk::reach_breadth_first(budget, start, &mut down, |step| {
            if let DownStep::At(state) = step {
                reached.push(state);
            }
            walk::Visit::<()>::Expand
        })
        .open_means(None);
        // Any partial answer could discard the only unknown route.
        if budget.spent() {
            return PassedValues::default();
        }
        // Each access uses every value reaching its parameter. A single helper with
        // many stores can otherwise retain a site for each store and receiver pair.
        let mut by_param: FxHashMap<RouteState<P>, Vec<Passed<V, P>>> = FxHashMap::default();
        // Route states are in parent-first order. Keep lengths so a shorter inferred
        // access can displace a typed one without rebuilding each path.
        let mut lengths = FxHashMap::default();
        for state @ (j, p, id) in reached {
            let length = match from[&state] {
                RouteStep::ScopeParam => 0,
                RouteStep::Passed(e) => depths[self.edges[e].from] + hops(e),
                RouteStep::HandedOn(parent, e) => lengths[&parent] + hops(e),
            };
            lengths.insert(state, length);
            let (prior, value) = &values[id];
            let query = (j, p, *prior);
            if let Some(&count) = uses.get(&query) {
                if !budget.take(count) {
                    return PassedValues::default();
                }
                let passed = by_param.entry(query).or_default();
                passed.push((value.clone(), state, length));
            }
        }
        PassedValues {
            by_param,
            prior_ids: stores.ids,
            from,
        }
    }

    /// Reads node `i` performs (read sites are local facts of every summary) of `forbid-reads`
    /// that `allow-reads` does not name. A class's own initialization reading its instance is no
    /// read.
    fn collect_reads(&mut self, cx: &CheckContext<'_>, b: &Boundary, i: usize, func: &FuncKey) {
        let all = (cx.index.summary(func).into_iter()).flat_map(|s| &s.typed_field_read_sites);
        let reads = self.facts(i, |m| &m.field_reads, all, |r| r.span);
        for r in reads.filter(|r| r.counts_for_contracts()) {
            self.judge_read(cx, b, (i, func), r, None);
        }
    }

    /// Judge the read `r` of node `i` (function `func`) of a project class's attribute, reached
    /// through `route` (`None`: the route to the node): a `forbid-reads` entry forbids it unless
    /// `allow-reads` names it.
    fn judge_read(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        r: &TypedFieldReadSite,
        route: Option<(usize, Chain<'_, 'a>)>,
    ) {
        let allowed = b
            .allowances
            .allow_reads
            .iter()
            .any(|a| a.matches_read(cx.decls, r));
        if allowed && !b.marks.reads.is_on() {
            return;
        }
        let own_init = |t: &ContractTarget| self.initializes(cx, i, &t.classes, r.obj_params);
        let hits = |entries: &[ContractTarget]| -> Vec<usize> {
            (entries.iter().enumerate())
                .filter(|(_, t)| t.matches_read(cx.decls, r) && !own_init(t))
                .map(|(k, _)| k)
                .collect()
        };
        let Some(&position) = hits(&b.forbid_reads).first() else {
            return;
        };
        if allowed {
            let allowing = (b.allowances.allow_reads.iter().enumerate())
                .filter(|(_, a)| a.matches_read(cx.decls, r));
            allowing.for_each(|(position, _)| b.marks.reads.set(position));
            return;
        }
        let text = forbidden_text(&b.forbid_reads[position], &r.class_qualname, &r.attr);
        let (nodes, edges) = (&self.nodes, &self.edges);
        if let Some((len, chain)) = route
            && let Some(found) = self.reads.get_mut(&text)
            && len < found.chain.len()
        {
            found.chain = chain(nodes, edges);
            found.span = r.span;
            found.kind = r.kind.describe();
            found.entry = Some(("forbid-reads", position));
        }
        let found = note(&mut self.reads, text, (func.fqn(), r.span), || {
            let chain = route.map_or_else(|| chain_to(nodes, i), |(_, chain)| chain(nodes, edges));
            (chain, r.span, r.kind.describe())
        });
        found.entry = found.entry.or(Some(("forbid-reads", position)));
    }

    /// A read of a name of a project module's namespace in node `i`'s own body (`a`, through the
    /// module object, an import, or a load in the module's own code) that a read entry names,
    /// as [`Self::collect_reads`] judges an attribute read: by `forbid-reads`, unless
    /// `allow-reads` names it.
    fn collect_name_read(&mut self, b: &Boundary, i: usize, site: SiteId, a: &ExternalAccess) {
        if !matches!(
            a.kind,
            AccessKind::NamespaceRead(_) | AccessKind::OwnGlobalRead
        ) {
            return;
        }
        let entries = NameEntries {
            allowances: &b.allowances.allow_reads,
            marks: &b.marks.reads,
            forbidden: ("forbid-reads", &b.forbid_reads),
        };
        if let Some((text, entry)) = forbidden_name(&a.name, &entries) {
            let nodes = &self.nodes;
            let found = note(&mut self.reads, text, site.clone(), || {
                (chain_to(nodes, i), a.span, a.kind.describe())
            });
            found.entry = found.entry.or(Some(entry));
        }
    }

    /// The writes of names of a project module's namespace in node `i`'s own body, through the
    /// module object or an import, under `global` in a function of the module, or changing in
    /// place the container a name holds, judged as [`Self::collect_name_read`] judges a read: by
    /// `forbid-writes`, unless `allow-writes` names them.
    fn collect_name_writes(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        func: &FuncKey,
    ) {
        let entries = NameEntries {
            allowances: &b.allowances.allow_writes,
            marks: &b.marks.writes,
            forbidden: ("forbid-writes", &b.forbid_writes),
        };
        let all = cx.external_accesses(func);
        for (_, a) in self.facts(i, |m| &m.external, all, |(_, a)| a.span) {
            if !matches!(a.kind, AccessKind::NamespaceWrite(_)) {
                continue;
            }
            if let Some((text, entry)) = forbidden_name(&a.name, &entries) {
                let nodes = &self.nodes;
                let found = note(
                    &mut self.writes,
                    WriteBucket::Forbidden(text),
                    (func.fqn(), a.span),
                    || (chain_to(nodes, i), a.span, a.kind.describe()),
                );
                found.entry = found.entry.or(Some(entry));
            }
        }
    }

    /// The reads in node `i`'s own body heki cannot tie to a class from that body: a read of a
    /// name the read entries name on an object of unknown class
    /// (`EffectSummary::unresolved_access_sites`, as `MUT206` reads them), and a read under a
    /// name heki cannot read on an object that may be of a class of the entries or of unknown
    /// class (`EffectSummary::computed_reads`). A read of a parameter's object is judged on each
    /// route the followed calls pass it on (`objects`, [`Self::passed_classes`]) as a read of
    /// each class they tie it to. With `unresolved = "report"`, the boundary reports the others
    /// as reads it cannot judge (one of unknown class on a route, a computed name), except a
    /// class's own initialization reading its instance, as in `collect_reads`.
    fn collect_untyped_reads<'c>(
        &mut self,
        cx: &CheckContext<'c>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        objects: &PassedValues<PassedObject>,
    ) {
        let summary = cx.index.summary(func);
        let mut unjudged: Vec<UnjudgedRead<'_>> = Vec::new();
        let mut typed: Vec<(TypedFieldReadSite, RouteState, usize)> = Vec::new();
        let all = summary.iter().flat_map(|s| &s.unresolved_access_sites);
        for a in self.facts(i, |m| &m.unresolved_accesses, all, |a| a.span) {
            let Access::Read(kind) = a.access else {
                continue;
            };
            // What the classes leave open is kept only for the reports of what the boundary
            // cannot judge.
            let entries = b.report_unresolved.then(|| b.reads_on_unknown(&a.name));
            let mut leave_open = |route| {
                if let Some(entries) = &entries {
                    unjudged.push(UnjudgedRead {
                        name: Some(&a.name),
                        class: None,
                        entries: entries.clone(),
                        kind,
                        span: a.span,
                        obj_params: a.obj_params,
                        route,
                    });
                }
            };
            let Some(routes) = passed_objects(objects, i, a.obj_params, None) else {
                leave_open(None);
                continue;
            };
            for &(ref object, state, length) in routes {
                if matches!(object, Some(PassedObject::Other { .. })) {
                    continue;
                }
                let Some(PassedObject::Class {
                    name: class,
                    via_protocol,
                    ..
                }) = object
                else {
                    leave_open(Some(state));
                    continue;
                };
                let site = TypedFieldReadSite {
                    class_qualname: class.to_string(),
                    attr: a.name.clone(),
                    kind,
                    obj_params: a.obj_params,
                    span: a.span,
                    through_protocol: via_protocol
                        .as_deref()
                        .is_some_and(|protocol| cx.decls.protocol_declares(protocol, &a.name)),
                    class_object: false,
                    implementer_class: false,
                    candidate: false,
                };
                if site.counts_for_contracts() {
                    typed.push((site, state, length));
                }
            }
        }
        for (site, state, length) in typed {
            let chain = |nodes: &Nodes, edges: &[Followed<'a>]| objects.route(nodes, edges, state);
            self.judge_read(cx, b, (i, func), &site, Some((length, &chain)));
        }
        if !b.report_unresolved {
            return;
        }
        let all = (summary.iter()).flat_map(|s| s.computed_reads.iter().flat_map(|c| c.iter()));
        for c in self.facts(i, |m| &m.computed_reads, all, |c| c.span) {
            let entries = (b.read_entries())
                .map(|(_, t)| t)
                .filter(|t| {
                    c.class
                        .as_ref()
                        .is_none_or(|class| t.classes.contains(class))
                })
                .collect();
            unjudged.push(UnjudgedRead {
                name: None,
                class: c.class.as_deref(),
                entries,
                kind: c.kind,
                span: c.span,
                obj_params: c.obj_params,
                route: None,
            });
        }
        let named = self.name_of(i, func).clone();
        for read in unjudged {
            let initializes =
                |t: &&ContractTarget| self.initializes(cx, i, &t.classes, read.obj_params);
            if read.entries.is_empty()
                || read.entries.iter().any(initializes)
                || b.allows_unresolved(
                    AllowList::Reads,
                    read.entries.iter().copied(),
                    read.class.map(MemberHolder::Class),
                    read.name,
                )
            {
                continue;
            }
            let (nodes, edges) = (&self.nodes, &self.edges);
            let attribute = read.name.map(str::to_owned);
            note_listed(
                &mut self.unjudged,
                Unjudged::Reads(attribute.clone()),
                (func.fqn(), read.span),
                || {
                    let chain = (read.route)
                        .map_or_else(|| chain_to(nodes, i), |s| objects.route(nodes, edges, s));
                    (chain, read.span, read.kind.describe())
                },
                || Listed {
                    path: (cx.index.file_of(func).expect("summarized")).to_path_buf(),
                    span: read.span,
                    function: named.fqn(),
                    what: ListedWhat::Read {
                        attribute,
                        kind: read.kind.as_str(),
                    },
                },
            );
        }
    }

    /// By node: the parameters of its function that every followed call into it binds to
    /// values whose calls are `known` (`ArgOrigin::handed`: functions all known, whose sites
    /// the reach follows; `ArgOrigin::members_handed`: a module whose functions the callee calls
    /// are; `None`, calling which runs nothing), or to a parameter of the caller bound so itself
    /// (a cell of one, for a nested function). The complement of what reaches the node unbound:
    /// every parameter of the scope function (its callers are outside the reach), and what a call
    /// binds to anything else, handed on down the calls passing the caller's parameter; one visit
    /// per node and parameter.
    fn bound_callables(
        &self,
        cx: &CheckContext<'_>,
        known: impl Fn(&heki_effect::ArgOrigin) -> bool,
    ) -> Vec<u64> {
        // By edge: the caller's parameter each callee parameter the call binds holds, or `None`
        // for a binding to known functions or `None`; the others are unbound.
        let bindings: Vec<FxHashMap<u8, Option<u8>>> = (self.edges.iter())
            .map(|e| {
                let decl = cx.decls.function_decl(&e.bc().callee);
                let first = decl
                    .and_then(|d| d.captured_params.as_deref())
                    .map(|c| c.first);
                let first = first.map_or(usize::MAX, usize::from);
                (e.bc().params.iter().enumerate().take(64))
                    .filter_map(|(k, arg)| {
                        let caller = match arg.param {
                            Some((q, None)) => Some(q),
                            None if k >= first && arg.may_params.count_ones() == 1 => {
                                u8::try_from(arg.may_params.trailing_zeros()).ok()
                            }
                            _ => None,
                        };
                        let known = known(arg);
                        let k = u8::try_from(k).ok()?;
                        (known || caller.is_some()).then_some((k, caller.filter(|_| !known)))
                    })
                    .collect()
            })
            .collect();
        let mut out_edges: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for (e, edge) in self.edges.iter().enumerate() {
            out_edges[edge.from].push(e);
        }
        let mut unbound: Vec<(usize, u8)> = (0..64).map(|k| (0, k)).collect();
        for (e, edge) in self.edges.iter().enumerate() {
            unbound.extend(
                (0..64u8)
                    .filter(|k| !bindings[e].contains_key(k))
                    .map(|k| (edge.to, k)),
            );
        }
        let handed_on = |(i, q): (usize, u8), out: &mut Vec<(usize, u8)>| {
            for &e in &out_edges[i] {
                let passed = bindings[e].iter().filter(|(_, caller)| **caller == Some(q));
                out.extend(passed.map(|(k, _)| (self.edges[e].to, *k)));
            }
        };
        let mut bound = vec![u64::MAX; self.nodes.len()];
        // The budget is unmetered: one visit per node and parameter.
        let budget = Budget::unmetered("eff_rules::Reach::bound_callables");
        let _ = walk::reach(&budget, unbound, handed_on, |(i, k)| {
            bound[i] &= !(1u64 << k);
            walk::Visit::<()>::Expand
        })
        .open_means(None);
        bound
    }

    /// The calls the boundary cannot judge in node `i`'s own body (`unresolved = "report"`):
    /// those heki resolves to no function (the blind spots of `heki recommend`), but a call of
    /// parameters the followed calls bind to known functions, or of a member of parameters they
    /// bind to modules whose functions of the members are known (`bound`, by
    /// [`Self::bound_callables`]), and a body it does not model or that only a stub declares
    /// (`EffectSummary::unknown_calls` without such a call, as `heki inspect`'s
    /// `purity.unknown_reach` lists it). A call heki lists more functions for than it follows is
    /// judged when `allow-calls` names each of them: the search would not enter them.
    fn collect_unjudged(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        i: usize,
        func: &FuncKey,
        (bound, modules): (u64, u64),
    ) {
        // The node runs its body: the function has a summary, kept with its file.
        let path = cx.index.file_of(func).expect("summarized");
        let summary = cx.index.summary(func);
        let blind = cx.index.files[path].blind_calls_of(func);
        let named = self.name_of(i, func).clone();
        let mut unresolved_here = false;
        for call in self.facts(i, |m| &m.blind, blind, |c| c.span) {
            let heki_effect::Blind::Unresolved {
                name,
                reason,
                values,
            } = &call.blind
            else {
                continue;
            };
            unresolved_here = true;
            let judged = |params: u64, bound: u64| params != 0 && params & !bound == 0;
            if judged(call.params, bound)
                || judged(call.receiver_params, modules)
                || self.resolved_on_receiver(i, call)
            {
                continue;
            }
            if let Some(values) = values.as_deref()
                && (values.iter()).all(|v| b.allows_callee(v))
            {
                values.iter().for_each(|v| b.mark_callee(v));
                continue;
            }
            let nodes = &self.nodes;
            note_listed(
                &mut self.unjudged,
                Unjudged::Calls,
                (func.fqn(), call.span),
                || {
                    let mut chain = chain_to(nodes, i);
                    chain.push(CallHop {
                        caller: named.clone(),
                        callee: name
                            .clone()
                            .unwrap_or_else(|| "a value computed in place".to_owned()),
                        span: call.span,
                        path: path.to_path_buf(),
                    });
                    (chain, call.span, "")
                },
                || Listed {
                    path: path.to_path_buf(),
                    span: call.span,
                    function: named.fqn(),
                    what: ListedWhat::Call {
                        callee: name.clone(),
                        reason: reason.as_str(),
                        parameter: reason.parameter().map(str::to_owned),
                    },
                },
            );
        }
        let stub = heki_effect::is_stub(path);
        let unmodeled = match self.owner_at(i) {
            Some((m, owner)) => m.owners.unmodeled[owner as usize] && !unresolved_here,
            // Such a call is why the function has `unknown_calls`, judged or not, also in a
            // lambda sharing the start's key.
            None => {
                let unresolved =
                    |c: &&BlindCall| matches!(c.blind, heki_effect::Blind::Unresolved { .. });
                summary.is_some_and(|s| s.unknown_calls) && !blind.iter().any(|c| unresolved(&c))
            }
        };
        if stub || unmodeled {
            let nodes = &self.nodes;
            // At the call reaching the function, or at the scope function itself.
            let reaching = nodes[i].2.as_ref().and_then(|(_, h)| h.last());
            // The site is in the body of the step's first hop's caller: a `via` route adds a
            // second hop from the function iterating the result, at the same site.
            let holder = nodes[i].2.as_ref().and_then(|(_, h)| h.first());
            let span = reaching.map_or(self.start_span, |h| h.span);
            let (what, reason) = if stub {
                ("a body only a stub declares", "stub-body")
            } else {
                ("a body heki does not model", "unmodeled-body")
            };
            note_listed(
                &mut self.unjudged,
                Unjudged::Calls,
                (func.fqn(), span),
                || (chain_to(nodes, i), span, what),
                || Listed {
                    path: reaching.map_or(path, |h| &h.path).to_path_buf(),
                    span,
                    function: holder.map_or(&named, |h| &h.caller).fqn(),
                    what: ListedWhat::Call {
                        callee: Some(named.fqn()),
                        reason,
                        parameter: None,
                    },
                },
            );
        }
    }

    /// The writes in node `i`'s own body heki cannot tie to a class from that body, of an
    /// attribute `forbid-writes` names (`EffectSummary::unresolved_write_sites`, as `MUT205`
    /// reads them). A write on a parameter's object whose entry a target distinguishes is judged
    /// on each route passing it a class ([`Self::passed_classes`]). With `unresolved = "report"`,
    /// the boundary reports the others as writes it cannot judge.
    fn collect_untyped_writes<'c>(
        &mut self,
        cx: &CheckContext<'c>,
        b: &Boundary,
        (i, func): (usize, &FuncKey),
        objects: &PassedValues<PassedObject>,
        entries: &mut EntryWrites,
    ) {
        let all = (cx.index.summary(func).into_iter()).flat_map(|s| &s.unresolved_write_sites);
        for w in self.facts(i, |m| &m.unresolved_writes, all, |w| w.span) {
            if w.name_param.is_some() {
                continue;
            }
            let (Unresolved::Receiver(attr), Some(routes)) = (
                &w.what,
                passed_objects(objects, i, w.obj_params, Some(&w.construction)),
            ) else {
                if b.report_unresolved {
                    self.judge_unjudged_write(cx, i, func, w, b, None);
                }
                continue;
            };
            // Only this site knows the key. Judge it here when a target distinguishes
            // entries, keeping any other change of the attribute at the caller.
            for &(ref object, state, length) in routes {
                match (object, &w.construction) {
                    (Some(PassedObject::Other { .. }), _) => continue,
                    (Some(object @ PassedObject::Class { name, .. }), construction) => {
                        let Some(charged) =
                            write_attribute(cx.decls, func, name, attr, WriteKind::IndirectHelper)
                        else {
                            continue;
                        };
                        let mut targets = b.forbid_writes.iter().chain(&b.allowances.allow_writes);
                        if !targets.any(|t| {
                            t.classes.contains(name.as_ref())
                                && t.matches_attr(charged)
                                && t.first_keyed().is_some()
                        }) {
                            continue;
                        }
                        if b.forbid_writes
                            .iter()
                            .any(|t| t.matches_entry(name, charged, None))
                        {
                            let param = usize::from(state.1);
                            let binding = (func.clone(), param, name.to_string(), attr.clone());
                            *entries.entry(binding).or_insert(true) &= w.entry.is_some();
                        }
                        if let Some(entry) = &w.entry
                            && !constructs(object, construction)
                        {
                            let path = cx.index.file_of(func).expect("summarized");
                            let site = TypedFieldWriteSite {
                                class_qualname: name.to_string(),
                                attr: charged.to_owned(),
                                kind: w.kind,
                                place: heki_ast::Place::new(path, w.span),
                                obj_params: w.obj_params,
                                fresh: false,
                                key: entry.0.clone(),
                                construction: construction.clone(),
                                contexts: 0,
                                via_chain: Vec::new(),
                                through_protocol: false,
                                key_from: entry.1,
                                passed: false,
                            };
                            count_fact();
                            self.keyed_writes.push(KeyedWrite {
                                node: i,
                                site,
                                receiver: Some((object.clone(), state, length)),
                            });
                        }
                        continue;
                    }
                    (Some(object @ PassedObject::New { .. }), construction)
                        if constructs(object, construction) =>
                    {
                        continue;
                    }
                    _ if !b.report_unresolved => continue,
                    _ => {}
                }
                let chain =
                    |nodes: &Nodes, edges: &[Followed<'a>]| objects.route(nodes, edges, state);
                self.record_unjudged_write(cx, i, func, w, b, chain);
            }
        }
    }

    /// The writes of node `i`'s own body under a name that is one of its parameters
    /// ([`Self::keyed_names`]), judged under each name the followed calls pass. A write on an
    /// object the route makes new is construction, as for every other write.
    fn collect_keyed_names(&mut self, cx: &CheckContext<'_>, i: usize, func: &FuncKey) {
        let all = (cx.index.summary(func).into_iter()).flat_map(|s| &s.unresolved_write_sites);
        for w in self.facts(i, |m| &m.unresolved_writes, all, |w| w.span) {
            if let Some(p) = w.name_param
                && !matches!(self.handed(i, &w.construction), Some(Handed::NoWitness))
            {
                count_fact();
                self.keyed_names.push((i, p, w.clone()));
            }
        }
    }

    /// Judge the write `w` of node `i` heki cannot tie to a class ([`Self::unjudged`]), reached
    /// through `chain` when a route passing its name is known.
    fn judge_unjudged_write<'c>(
        &mut self,
        cx: &CheckContext<'c>,
        i: usize,
        func: &FuncKey,
        w: &UnresolvedWriteSite,
        b: &Boundary,
        chain: Option<Chain<'_, 'a>>,
    ) {
        let route = match self.handed(i, &w.construction) {
            Some(Handed::NoWitness) => return,
            Some(Handed::OtherBy(from, state)) => Some((Rc::clone(from), *state)),
            Some(Handed::Other) | None => None,
        };
        self.record_unjudged_write(cx, i, func, w, b, |nodes, edges| {
            route
                .map(|(from, state)| route_of(nodes, edges, &from, state))
                .or_else(|| chain.map(|chain| chain(nodes, edges)))
                .unwrap_or_else(|| chain_to(nodes, i))
        });
    }

    /// A receiver's route already accounts for the freshness of the object. Another write
    /// on the same parameter under a computed name can take a different route.
    fn record_unjudged_write<'c>(
        &mut self,
        cx: &CheckContext<'c>,
        i: usize,
        func: &FuncKey,
        w: &UnresolvedWriteSite,
        b: &Boundary,
        chain: impl FnOnce(&Nodes, &[Followed<'a>]) -> Vec<CallHop>,
    ) {
        if b.allow_fresh && w.construction == Construction::Yes {
            return;
        }
        let named = b.writes_unresolved(cx, w);
        // A class's own initialization (constructing a fresh object) is not a write, as in
        // `collect_writes`, also through the helpers it hands `self` to. Which target the
        // write hits is not known, so the initialization of a class of any target it may hit
        // decides, as for `MUT205`.
        if named.is_empty()
            || (named.iter()).any(|t| self.initializes(cx, i, &t.classes, w.obj_params))
        {
            return;
        }
        let (holder, attr) = match &w.what {
            Unresolved::Receiver(attr) => (None, Some(attr.clone())),
            Unresolved::Name(class) | Unresolved::Existing(class) => {
                (Some(MemberHolder::Class(class)), None)
            }
            Unresolved::Module(module) => (Some(MemberHolder::Module(module)), None),
            Unresolved::Anything => (None, None),
            Unresolved::AnyModule(name) => (None, name.clone()),
            Unresolved::Items(_) => (None, Some(heki_effect::ITEMS_ATTR.to_owned())),
        };
        let entries = named.iter().copied();
        if b.allows_unresolved(AllowList::Writes, entries, holder, attr.as_deref()) {
            return;
        }
        let (nodes, edges) = (&self.nodes, &self.edges);
        let named = self.name_of(i, func);
        let listed = || Listed {
            path: (cx.index.file_of(func).expect("summarized")).to_path_buf(),
            span: w.span,
            function: named.fqn(),
            what: ListedWhat::Write {
                attribute: attr.clone(),
                kind: w.kind.as_str(),
            },
        };
        let unjudged = match holder {
            _ if matches!(w.what, Unresolved::AnyModule(_)) => {
                Unjudged::AnyModuleWrites(attr.clone())
            }
            Some(MemberHolder::Module(module)) => Unjudged::ModuleWrites(module.to_owned()),
            Some(MemberHolder::Class(class)) => {
                Unjudged::Writes(Some(class.to_owned()), attr.clone())
            }
            None => Unjudged::Writes(None, attr.clone()),
        };
        note_listed(
            &mut self.unjudged,
            unjudged,
            (func.fqn(), w.span),
            || (chain(nodes, edges), w.span, w.kind.describe()),
            listed,
        );
    }

    /// What node `i` accesses outside the project in its own body that the boundary forbids
    /// (local facts of the index, kept for what some boundary forbids): calls of external
    /// `forbid-calls` entries, reads of module attributes `forbid-reads` names, and the
    /// accesses of the [`CatalogToken`]s. A call `allow-calls` names is allowed.
    fn collect_external(&mut self, cx: &CheckContext<'_>, b: &Boundary, i: usize, func: &FuncKey) {
        let named = self.name_of(i, func).clone();
        let all = cx.external_accesses(func);
        for (path, a) in self.facts(i, |m| &m.external, all, |(_, a)| a.span) {
            let call = a.kind == AccessKind::Call;
            if call && b.allows_symbol(cx, &a.name) {
                let noted = b.calls && !b.forbid_calls.calling_external(a).is_empty()
                    || b.forbids_environment(cx, a).is_some()
                    || b.forbids_environment_write(cx, a).is_some()
                    || b.forbids_nondeterminism(cx, a).is_some();
                if b.marks.callees.is_on() && noted {
                    b.mark_named(cx, &a.name, &a.name);
                }
                continue;
            }
            let site: SiteId = (func.fqn(), a.span);
            if b.checks_reads() {
                self.collect_name_read(b, i, site.clone(), a);
            }
            let nodes = &self.nodes;
            // A call's chain ends with the hop to the function called; node `i` reads or
            // imports itself.
            let chain = || {
                let mut chain = chain_to(nodes, i);
                chain.extend(call.then(|| CallHop {
                    caller: named.clone(),
                    callee: a.name.clone(),
                    span: a.span,
                    path: path.to_path_buf(),
                }));
                chain
            };
            let (calls, read) = match a.kind {
                AccessKind::Call if b.calls => (b.forbid_calls.calling_external(a), None),
                AccessKind::Read if b.checks_reads() => {
                    (Vec::new(), b.forbidden_external_read(&a.name))
                }
                _ => (Vec::new(), None),
            };
            for t in calls {
                let found = note(&mut self.calls, vec![t], site.clone(), || {
                    (chain(), a.span, a.kind.describe())
                });
                found.called.insert(site.clone(), a.name.clone());
            }
            if let Some((text, entry)) = read {
                let found = note(&mut self.reads, text, site.clone(), || {
                    (chain(), a.span, a.kind.describe())
                });
                found.entry = found.entry.or(Some(entry));
            }
            let reads = [
                b.forbids_environment(cx, a),
                b.forbids_nondeterminism(cx, a),
            ];
            for forbidden in reads.into_iter().flatten() {
                note_environment(&mut self.environment, forbidden, site.clone(), || {
                    (chain(), a.span, a.kind, a.name.clone())
                });
            }
            if let Some(forbidden) = b.forbids_environment_write(cx, a) {
                note_environment(&mut self.environment, forbidden, site, || {
                    let name = match &a.key {
                        Some(key) => format!("{}[{key:?}]", a.name),
                        None => a.name.clone(),
                    };
                    (chain(), a.span, a.kind, name)
                });
            }
        }
    }

    /// Parameters of the scope function that a reached function mutates
    /// ([`Self::param_holds`]), and the distinct sites of those changes (each in the body making
    /// it).
    fn mutated_params(&self, cx: &CheckContext<'_>, params: usize) -> (u64, BTreeSet<SiteId>) {
        self.changed_params(cx, &self.param_holds(params, false))
    }

    /// By node, what the parameters of its function hold of the first `params` parameters of
    /// the start, through followed edges only (a forward flow of "callee parameter k is start
    /// parameter p, or an object it holds" bits, and of "callee parameter k is a shallow copy of
    /// start parameter p" bits, whose changes count only below the copy's top level). Each of
    /// those parameters of the start holds itself, or, with `copies`, a shallow copy of itself.
    fn param_holds(&self, params: usize, copies: bool) -> Vec<Option<ParamHolds>> {
        let mut into: Vec<Vec<(usize, &BoundCallee)>> = vec![Vec::new(); self.nodes.len()];
        let mut out_of: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for e in &self.edges {
            into[e.to].push((e.from, e.bc()));
            out_of[e.from].push(e.to);
        }
        let readers = |i: usize, out: &mut Vec<usize>| out.extend(&out_of[i]);
        let transfer = |node: usize, known: &walk::Facts<ParamHolds>| -> Option<ParamHolds> {
            let mut held = ParamHolds::new();
            if node == 0 {
                for p in 0..params.min(64) {
                    let bit = 1u64 << p;
                    let bits = if copies { (0, bit) } else { (bit, 0) };
                    held.insert(p, (Or(bits.0), Or(bits.1)));
                }
            }
            for &(from, bc) in &into[node] {
                let of = |p: u8| {
                    let bits = known.get(from).and_then(|h| h.get(&usize::from(p)));
                    bits.map_or((0, 0), |(full, below)| (full.0, below.0))
                };
                hand_params(bc, of, &mut held);
            }
            // No bits are no fact: a node holding none gains nothing and requeues no callee.
            (!held.is_empty()).then_some(held)
        };
        // A node is visited once, then again only after a node calling it gains a bit of one of
        // its parameters' two masks: at most the bits of every node's parameters.
        let parameters: usize = (0..self.nodes.len())
            .map(|j| {
                let called = into[j].iter().map(|(_, bc)| bc.params.len()).max();
                called.unwrap_or(0).max(if j == 0 { params } else { 0 })
            })
            .sum();
        let spec = Sparse {
            nodes: self.nodes.len(),
            readers: &readers,
            max_visits: u32::try_from(1 + 2 * 64 * parameters).unwrap_or(u32::MAX),
        };
        let budget = Budget::unmetered("eff_rules::Reach::mutated_params");
        // Never open: the budget is unmetered and the visits stay within the limit above. Open,
        // no change of a parameter would be known, and none reported.
        let found = fixpoint(&budget, spec, transfer).map(walk::Facts::into_vec);
        found.open_means(Vec::new())
    }

    /// The parameters of the start that a reached function mutates, by what each node's
    /// parameters hold of them (`found`, [`Self::param_holds`]), and the distinct sites of those
    /// changes (each in the body making it).
    fn changed_params(
        &self,
        cx: &CheckContext<'_>,
        found: &[Option<ParamHolds>],
    ) -> (u64, BTreeSet<SiteId>) {
        let mut out = 0;
        let mut sites = BTreeSet::new();
        for (i, (func, facts, _)) in self.nodes.iter().enumerate() {
            let Some(local) = body_locals(cx, func, *facts) else {
                continue;
            };
            for k in (0..64u8).filter(|k| local.mutates_params & (1u64 << k) != 0) {
                let changes = local.param_change_sites.get(&k).into_iter().flatten();
                let changes: Vec<Span> = (changes.copied())
                    .filter(|&span| !self.outside_root(i, span))
                    .collect();
                // The lambdas sharing the start's key, and so its summary, change their own.
                if changes.is_empty() && i == 0 && !matches!(self.root, RootCode::Whole) {
                    continue;
                }
                let (full, below) = holds_of(found, i, k);
                let below = below
                    & if local
                        .changed_param_attrs
                        .get(&k)
                        .is_some_and(|a| !a.is_empty())
                    {
                        u64::MAX
                    } else {
                        0
                    };
                let scope_params = full | below;
                if scope_params != 0 {
                    out |= scope_params;
                    sites.extend(changes.iter().map(|span| (func.fqn(), *span)));
                }
            }
        }
        (out, sites)
    }

    /// Note a project callee of `site` the search does not follow (run where `into` and `place`
    /// say) when the bare contract follows it: the contracts differ only by their allowances,
    /// so they refuse it.
    fn note_refused(
        &mut self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        (i, site): (usize, &CallSite),
        bc: &BoundCallee,
        (into, place, receivers): (Facts, Place, Receivers),
    ) {
        let bare = b.bare.as_deref();
        if let Some(d) = bare.and_then(|bare| bare.follows(cx, site, &bc.callee, into)) {
            count_fact();
            self.refused.push(Refused {
                node: (bc.callee.clone(), d.from, place, receivers),
                span: site.span,
                refusing: b.refusing_callees(cx, site, &bc.callee, &d),
                passed: Vec::new(),
            });
            self.refused_at.push((i, bc.clone()));
        }
    }

    /// The callees the allowances refused ([`Self::refused`]), each, with `mutates-params`, with
    /// what its parameters hold of the first `params` parameters of the scope function at the
    /// call ([`Refused::passed`]): the bare search past it counts a change of a parameter only
    /// through them.
    fn into_refused(mut self, b: &Boundary, params: usize) -> Vec<Refused> {
        if b.mutates_params.is_some() && !self.refused.is_empty() {
            let found = self.param_holds(params, false);
            for (r, (i, bc)) in self.refused.iter_mut().zip(&self.refused_at) {
                let mut passed = ParamHolds::new();
                hand_params(bc, |p| holds_of(&found, *i, p), &mut passed);
                r.passed = (passed.iter())
                    .map(|(k, (held, copied))| (*k, (held.0, copied.0)))
                    .collect();
            }
        }
        self.refused
    }

    /// What the search with the bare contract `b` found ([`BareFound`]).
    fn bare_found(&self, cx: &CheckContext<'_>, b: &Boundary) -> BareFound {
        let other = self.cut
            || !(self.exec.is_empty()
                && self.writes.is_empty()
                && self.reads.is_empty()
                && self.calls.is_empty()
                && self.unjudged.is_empty()
                && self.environment.is_empty());
        let changes = if other || b.mutates_params.is_none() {
            (0, 0)
        } else {
            let changed = |copies| (self.changed_params(cx, &self.param_holds(64, copies))).0;
            (changed(false), changed(true))
        };
        BareFound { other, changes }
    }

    fn report(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        unit: &ModuleUnit<'_>,
        f: &IrFunction,
        key: &FuncKey,
        out: &mut Vec<Diagnostic>,
    ) {
        let forbids = |what: String| format!("{what}, which {} forbids", b.label);
        let help = || b.note.clone();
        // The contract of a report, and the entry of it the access matched.
        let of_boundary = |d: &mut Diagnostic, entry: Option<(&'static str, usize)>| {
            d.contracts = contract_places([b.index]);
            d.contract_entries = (entry.into_iter())
                .map(|(list, position)| ContractEntry::new(b.index, list, position))
                .collect();
        };
        // What the code reaches is the target without the boundary's name, which a baseline of
        // version 8 keys the report by.
        let reaching = |d: &mut Diagnostic, name: String| {
            let sites = d.sites.max(1);
            d.reached = vec![Reached { name, sites }];
        };
        // A blocking call's report names the effect and the call that has it, as `EFF101` and
        // `EFF105` name what they report ([`Diagnostic::finding`]).
        let mut emit =
            |found: &Found, target: String, message: String, entry, finding, claim_sinks| {
                let span = found.chain.first().map_or(found.span, |h| h.span);
                if let Some(d) = cx.emit(
                    out,
                    "EFF201",
                    unit,
                    span,
                    &key.qualname,
                    format!("{}:{target}", b.name),
                    message,
                    help(),
                    &found.chain,
                ) {
                    d.sites = u32::try_from(found.sites.len()).unwrap_or(u32::MAX);
                    d.unresolved_sites = listed_sites(found);
                    of_boundary(d, entry);
                    let sites = d.sites.max(1);
                    d.reached = (found.called_reached()).unwrap_or_else(|| {
                        vec![Reached {
                            name: target,
                            sites,
                        }]
                    });
                    d.finding = finding;
                    d.claim_sinks = claim_sinks;
                }
            };
        let forbid = |position: Option<usize>| position.map(|p| ("forbid", p));
        for (effect, found) in &self.exec {
            let sink = found.chain.last().map_or("", |h| h.callee.as_str());
            let via = match found.chain.as_slice() {
                [first, _, ..] => format!(" via `{}`", first.callee),
                _ => String::new(),
            };
            let name = effect_name(*effect);
            // The report spells the effect as the `forbid` token naming it alone does
            // (`blocking-db`), and the baseline key keeps its catalog name (`blocking_db`).
            let token = name.replace('_', "-");
            let message = forbids(format!(
                "`{}` reaches {token} (`{sink}`{via})",
                key.qualname
            ));
            let chain: Vec<&CallHop> = found.chain.iter().collect();
            let claim_sinks = (found.chain.last())
                .and_then(|h| {
                    self.forbidden_targets
                        .get(&(h.path.as_path(), h.span.start, *effect))
                })
                .map(|targets| targets.iter().cloned().collect())
                .unwrap_or_default();
            emit(
                found,
                name.to_owned(),
                message,
                forbid(b.effects.get(effect).copied()),
                Some(blocking_finding(
                    *effect,
                    &chain,
                    &chain[chain.len().saturating_sub(1)..],
                )),
                claim_sinks,
            );
        }
        let via_first = |found: &Found| {
            found
                .chain
                .first()
                .map(|h| format!(" via `{}`", h.callee))
                .unwrap_or_default()
        };
        for (bucket, found) in &self.writes {
            let via = via_first(found);
            match bucket {
                WriteBucket::Forbidden(attr) => {
                    let message = forbids(format!(
                        "`{}` writes `{attr}` ({}{via})",
                        key.qualname, found.kind
                    ));
                    emit(found, attr.clone(), message, found.entry, None, Vec::new());
                }
                WriteBucket::UnresolvedKey(container) => {
                    let message = format!(
                        "`{}` writes an entry of `{container}` under a key heki cannot tell ({}{via}), where {} names some of its entries",
                        key.qualname, found.kind, b.label
                    );
                    emit(
                        found,
                        format!("{container}[?]"),
                        message,
                        found.entry,
                        None,
                        Vec::new(),
                    );
                }
            }
        }
        // Reads and calls name their kind in the target: one boundary may forbid writing and
        // reading the same `Class.attr`, and a report of each must stay a report of its own.
        for (attr, found) in &self.reads {
            let via = via_first(found);
            let message = forbids(format!(
                "`{}` reads `{attr}` ({}{via})",
                key.qualname, found.kind
            ));
            emit(
                found,
                format!("reads:{attr}"),
                message,
                found.entry,
                None,
                Vec::new(),
            );
        }
        for (group, found) in &self.calls {
            let (target, called) = group_texts(&b.forbid_calls, group, None);
            let via = match found.chain.as_slice() {
                [first, _, ..] => format!(" (via `{}`)", first.callee),
                _ => String::new(),
            };
            let message = forbids(format!("`{}` {} {called}{via}", key.qualname, found.kind));
            // The first of the targets the call matches, as the report's target lists them.
            let first = group.first().map(|&t| ("forbid-calls", t));
            emit(
                found,
                format!("calls:{target}"),
                message,
                first,
                None,
                Vec::new(),
            );
        }
        for (&token, (found, how, name)) in &self.environment {
            // The verb of `nondeterminism` is the first site's.
            let does = match token {
                CatalogToken::WritesEnvironmentVariables => "writes the environment",
                CatalogToken::Nondeterminism => "",
                CatalogToken::ReadsEnvironment
                | CatalogToken::ReadsEnvironmentVariables
                | CatalogToken::ImportProbes => "reads the environment",
            };
            let (does, what) = match how {
                EnvironmentUse::Call => (does, format!("calls `{name}`")),
                EnvironmentUse::Read => (does, format!("reads `{name}`")),
                EnvironmentUse::ImportProbe => (does, format!("probes the import of `{name}`")),
                EnvironmentUse::Write => (does, format!("changes `{name}`")),
                EnvironmentUse::Clock => ("reads the clock", format!("calls `{name}`")),
                EnvironmentUse::Random => ("draws a random value", format!("calls `{name}`")),
            };
            // A call's chain ends at the function called.
            let calls_through = match how {
                EnvironmentUse::Call | EnvironmentUse::Clock | EnvironmentUse::Random => {
                    found.chain.len() > 1
                }
                _ => !found.chain.is_empty(),
            };
            let via = if calls_through {
                via_first(found)
            } else {
                String::new()
            };
            let message = forbids(format!("`{}` {does} ({what}{via})", key.qualname));
            emit(
                found,
                token.name().to_owned(),
                message,
                forbid(b.token_place(token)),
                None,
                Vec::new(),
            );
        }
        for (kind, found) in &self.unjudged {
            let cannot = format!("{} cannot tell what it does there", b.label);
            let via_callee = |hops: usize| match found.chain.as_slice() {
                [first, ..] if found.chain.len() > hops => format!(" via `{}`", first.callee),
                _ => String::new(),
            };
            let (target, message) = match kind {
                Unjudged::Calls => {
                    let what = match found.kind {
                        // The chain ends at the call heki cannot resolve.
                        "" => {
                            let callee = found.chain.last().map_or("", |h| h.callee.as_str());
                            format!("a call heki cannot resolve (`{callee}`{})", via_callee(1))
                        }
                        body => match via_callee(0) {
                            via if via.is_empty() => body.to_owned(),
                            via => format!("{body} ({})", via.trim_start()),
                        },
                    };
                    let message = format!("`{}` reaches {what}, so {cannot}", key.qualname);
                    ("unresolved-calls".to_owned(), message)
                }
                Unjudged::Writes(class, attr) => {
                    let name = match attr.as_deref() {
                        None => "an attribute named at run time".to_owned(),
                        Some(heki_effect::ITEMS_ATTR) => "an item".to_owned(),
                        Some(a) => format!("`{a}`"),
                    };
                    let object = class.as_deref().map_or_else(
                        || "an object of unknown class".to_owned(),
                        |class| format!("an instance of `{class}`"),
                    );
                    let message = format!(
                        "`{}` writes {name} on {object} ({}{}), so {cannot}",
                        key.qualname,
                        found.kind,
                        via_callee(0)
                    );
                    let target = format!("unresolved-writes:{}", attr.as_deref().unwrap_or("*"));
                    (target, message)
                }
                Unjudged::ModuleWrites(module) => {
                    let message = format!(
                        "`{}` writes a name named at run time in module `{module}` ({}{}), so {cannot}",
                        key.qualname,
                        found.kind,
                        via_callee(0)
                    );
                    ("unresolved-writes:*".to_owned(), message)
                }
                Unjudged::AnyModuleWrites(name) => {
                    let what = name.as_deref().map_or_else(
                        || "a name named at run time".to_owned(),
                        |n| format!("`{n}`"),
                    );
                    let message = format!(
                        "`{}` writes {what} in a module heki cannot name ({}{}), so {cannot}",
                        key.qualname,
                        found.kind,
                        via_callee(0)
                    );
                    let target = format!("unresolved-writes:{}", name.as_deref().unwrap_or("*"));
                    (target, message)
                }
                Unjudged::Reads(attr) => {
                    let what = attr.as_deref().map_or_else(
                        || "an attribute under a name heki cannot read".to_owned(),
                        |a| format!("`{a}` on an object of unknown class"),
                    );
                    let message = format!(
                        "`{}` reads {what} ({}{}), so {cannot}",
                        key.qualname,
                        found.kind,
                        via_callee(0)
                    );
                    let target = format!("unresolved-reads:{}", attr.as_deref().unwrap_or("*"));
                    (target, message)
                }
            };
            emit(found, target, message, None, None, Vec::new());
        }
        if let Some(position) = b.mutates_params {
            let (bits, sites) = self.mutated_params(cx, f.params.len());
            if bits != 0 {
                let names: Vec<String> = f
                    .params
                    .iter()
                    .take(64)
                    .enumerate()
                    .filter(|(k, _)| bits & (1u64 << k) != 0)
                    .map(|(_, p)| format!("`{}`", p.name))
                    .collect();
                if let Some(d) = cx.emit(
                    out,
                    "EFF201",
                    unit,
                    f.span,
                    &key.qualname,
                    format!("{}:mutates-params", b.name),
                    forbids(format!(
                        "`{}` mutates its parameters ({})",
                        key.qualname,
                        names.join(", ")
                    )),
                    help(),
                    &[],
                ) {
                    d.sites = u32::try_from(sites.len().max(1)).unwrap_or(u32::MAX);
                    of_boundary(d, forbid(Some(position)));
                    reaching(d, "mutates-params".to_owned());
                }
            }
        }
    }
}
