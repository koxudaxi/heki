//! `MUT208` (`write-without-invalidation`): a write to a declared `invalidation` target that
//! some normal path of the writing function leaves unannounced.
//!
//! The summaries carry the facts (`heki_effect::invalidation`): each function's writes that no
//! invalidator follows on every path to a normal return, directly or through calls, with the
//! writes private helpers pass up. This rule decides where they are reported: a private helper
//! hands them to its callers (they are in its callers' summaries when their call is not
//! announced either), and a function every caller path of which announces the change after
//! calling it (invalidation in bulk by a caller) is not reported.

use super::allowed_examples::{AllowedExamples, ExampleTable, place_functions};
use super::call_views::Made;
use super::{Accessed, MergedReports, is_private};
use crate::allowance_uses::{AllowanceUses, EntryMarks};
use crate::contracts::{ConfigContracts, InvalidationNames};
use crate::{CheckContext, RuleConfigError, SitesByCaller};
use heki_ast::text;
use heki_ast::text::{Piece, Text};
use heki_diagnostics::{ContractEntry, Diagnostic};
use heki_effect::{
    ContractClass, CoveredAfter, FuncKey, Reach, Unannounced, UnmetWrite, body_runs_at,
    builds_written_object, is_initializer, known_by, reach_across,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;

/// `MUT208`: writes to declared `invalidation` targets that some normal path leaves
/// unannounced (no call reaches one of the contract's invalidators).
pub(crate) fn run(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled("MUT208") || cx.config.invalidation.is_empty() {
        return Ok(());
    }
    let names = ConfigContracts::new(cx.config, cx.kb)?;
    let label = |c: usize| {
        let rule = &cx.config.invalidation[c];
        (cx.config.sources).label("invalidation", c, &rule.name)
    };
    let sites = cx.sites_by_caller();
    let covers = CoveredAfter::new(cx.index);
    let exempt = exemptions(cx, &names);
    let files = &cx.index.files;
    let mut checked: Vec<_> = (cx.units.iter())
        .filter_map(|unit| Some((files.get(&unit.input.path)?, unit)))
        .collect();
    checked.sort_by_key(|(file, _)| &file.path);
    // Per contract: two contracts naming one target are two reports.
    let mut merged: Vec<MergedReports<'_>> = cx
        .config
        .invalidation
        .iter()
        .map(|_| MergedReports::default())
        .collect();
    // Per contract: the place in `targets` of the target each report's target names.
    let mut entries: Vec<FxHashMap<String, usize>> = cx
        .config
        .invalidation
        .iter()
        .map(|_| FxHashMap::default())
        .collect();
    for (file, unit) in checked {
        let path = file.path.as_path();
        let _judging = crate::allowance_uses::Judging::file(path);
        // Every function once, from its defining file.
        let mut funcs: Vec<_> = file
            .functions
            .iter()
            .filter(|(k, s)| !s.unmet_invalidation.is_empty() && cx.index.file_of(k) == Some(path))
            .collect();
        funcs.sort_by(|a, b| a.0.cmp(b.0));
        for (key, s) in funcs {
            // A private helper's writes are its callers' to announce: they are in the callers'
            // summaries where a call is not announced. Without resolved callers there is nothing
            // to check them against.
            if is_private(&key.qualname) {
                continue;
            }
            for u in &s.unmet_invalidation {
                // The index was built with these contracts, so the contract exists.
                let rule = &cx.config.invalidation[usize::from(u.contract)];
                let exempt = &exempt[usize::from(u.contract)];
                if announced_by_callers(cx, (&sites, &covers), exempt, key, u) {
                    continue;
                }
                // The configured target that names the write, as the summary matched it.
                let classes = ContractClass::lineage(cx.decls, &u.class_qualname);
                let contract = &names.invalidations[usize::from(u.contract)];
                let matched = contract.target(&classes, &u.attr);
                let target = (matched.map(|(_, text)| text.to_owned()))
                    .unwrap_or_else(|| format!("{}.{}", u.class_qualname, u.attr));
                let (report_target, named) =
                    reported_names(&rule.name, &target, &u.class_qualname, &u.attr);
                if let Some((position, _)) = matched {
                    (entries[usize::from(u.contract)].entry(report_target.clone()))
                        .or_insert(position);
                }
                let writer = u
                    .via_chain
                    .last()
                    .map_or_else(|| key.fqn(), |h| h.callee.clone());
                let via = u
                    .via_chain
                    .last()
                    .map(|h| format!(" via `{}`", h.callee))
                    .unwrap_or_default();
                let quoted = format!("`{named}`");
                let name = super::Named {
                    target: &report_target,
                    named: &quoted,
                    rank: 0,
                    contract: usize::from(u.contract),
                };
                let member = format!("{}.{}", u.class_qualname, u.attr);
                merged[usize::from(u.contract)].add(
                    &unit.input.path,
                    key,
                    u.span,
                    (report_target.clone(), name, Accessed::of_class(&member, &u.class_qualname)),
                    (writer, u.origin.span),
                    rule.message.as_deref(),
                    || {
                        let mut message = Text::from(format!(
                            "`{}` writes `{named}` ({}){via} and returns on some path without calling an invalidator of {}",
                            key.qualname,
                            u.kind.describe(),
                            label(usize::from(u.contract)),
                        ));
                        match &u.why {
                            Some(Unannounced::OnAnother(on)) => {
                                message.push_str(&format!(": `{on}` is called on another object"));
                            }
                            // One in another file is handled by a helper the report leads to.
                            Some(Unannounced::Handled(at)) if at.path == unit.input.path => {
                                message.append(text![
                                    ": an exception after the write is handled at line ",
                                    Piece::Line(at.clone())
                                ]);
                            }
                            _ => {}
                        }
                        message
                    },
                    || heki_effect::owned_chain(&u.via_chain),
                    &super::Entering::default(),
                );
            }
        }
    }
    for (c, m) in merged.into_iter().enumerate() {
        let emitted = out.len();
        m.emit(cx, ("MUT208", "announcing writers"), out, |examples| {
            let found = cx.shared_tables().announcing_writers.get(cx.decls, || {
                (0..names.invalidations.len())
                    .map(|c| AllowedExamples::every(|every| announcing(cx, (c, &names), every)))
                    .collect()
            });
            examples.take_from(&found[c]);
        });
        for d in &mut out[emitted..] {
            let entry = entries[c].get(d.target.as_str());
            d.contract_entries = (entry.into_iter())
                .map(|&position| ContractEntry::new(c, "targets", position))
                .collect();
        }
    }
    Ok(())
}

/// The functions doing what a report of each contract can show ([`announcing`]).
pub(crate) type AnnouncingWriters = Vec<ExampleTable<String>>;

/// Find the functions that write a target of the contract at `c` and announce it, and its exempt
/// writers.
fn announcing<'a>(
    cx: &CheckContext<'a>,
    (c, names): (usize, &ConfigContracts),
    examples: &mut AllowedExamples<'a, String>,
) {
    let contract = &names.invalidations[c];
    let bit = u8::try_from(c).expect("at most `MAX_INVALIDATIONS` contracts");
    let reported = |class: &str, attr: &str| {
        let classes = ContractClass::lineage(cx.decls, class);
        let (_, target) = contract.target(&classes, attr)?;
        let name = &cx.config.invalidation[c].name;
        Some(reported_names(name, target, class, attr))
    };
    let mut add = |key, path, (report_target, named): (String, String)| {
        let quoted = format!("`{named}`");
        let name = super::Named {
            target: &report_target,
            named: &quoted,
            rank: 0,
            contract: c,
        };
        examples.add((&report_target, name), key, path);
    };
    for (key, path, s) in place_functions(cx) {
        // An exempt writer's writes need no announcement of their own.
        if contract.exempts(cx.decls, key) {
            let own = s
                .typed_field_write_sites
                .own
                .iter()
                .filter(|w| w.via_chain.is_empty() && !w.construction.is_new());
            for w in own.filter_map(|w| reported(&w.class_qualname, &w.attr)) {
                add(key, path, w);
            }
        }
        // A function that leaves one write of a target unannounced, its own or a
        // helper's, announces none: calling it leaves the change unannounced.
        let unannounced: FxHashSet<String> = (s.unmet_invalidation.iter())
            .filter(|u| u.contract == bit)
            .filter_map(|u| reported(&u.class_qualname, &u.attr))
            .map(|(report_target, _)| report_target)
            .collect();
        let flows = cx.index.files[path].flows.get(key).into_iter().flatten();
        let writes = flows.flat_map(|f| &f.writes);
        let targets = (writes.filter(|w| w.contracts & (1 << c) != 0))
            .filter_map(|w| reported(&w.class_qualname, &w.attr));
        for w in targets.filter(|(target, _)| !unannounced.contains(target)) {
            add(key, path, w);
        }
    }
}

/// What makes a function an exempt writer of one contract: its `allowed-writers` entries (the
/// summaries give it those bits of [`heki_effect::Contracts::exempt_writer`]), with the marks of
/// the key (`unused-allowances`).
struct Exemption<'n> {
    names: &'n InvalidationNames,
    /// The calls that announce a change for the function they call.
    made: Made,
    writers: EntryMarks,
}

impl Exemption<'_> {
    fn exempts_writer(&self, cx: &CheckContext<'_>, key: &FuncKey) -> bool {
        self.names.exempts(cx.decls, key)
    }

    /// Mark the entries that make `key` an exempt writer.
    fn mark(&self, cx: &CheckContext<'_>, key: &FuncKey) {
        if self.writers.is_on() {
            (self.names.exempt_entries(cx.decls, key)).for_each(|p| self.writers.set(p));
        }
    }
}

fn exemptions<'n>(cx: &CheckContext<'_>, names: &'n ConfigContracts) -> Vec<Exemption<'n>> {
    (names.invalidations.iter().enumerate())
        .map(|(c, names)| Exemption {
            names,
            made: Made::of(&cx.config.invalidation[c].allowed_writers),
            writers: AllowanceUses::marks(cx.allowance_uses, "invalidation", c, "allowed-writers"),
        })
        .collect()
}

/// Mark the `allowed-writers` entries exempting a function whose writes its exemption leaves
/// unannounced (`EffectSummary::exempt_unannounced`): they allowed a write `MUT208` would judge.
/// It follows from the index alone, whichever files are checked, so it is judged once per state.
pub(crate) fn mark_exempt_writers(
    cx: &CheckContext<'_>,
    _: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !cx.selection.is_enabled("MUT208") || cx.config.invalidation.is_empty() {
        return Ok(());
    }
    let names = ConfigContracts::new(cx.config, cx.kb)?;
    let exempt = exemptions(cx, &names);
    if !exempt.iter().any(|e| e.writers.is_on()) {
        return Ok(());
    }
    // A private writer counts whether or not its callers announce what it leaves unannounced.
    for (key, s) in cx.defined_functions() {
        for (c, exempt) in exempt.iter().enumerate() {
            if s.exempt_unannounced & 1 << c != 0 {
                exempt.mark(cx, key);
            }
        }
    }
    Ok(())
}

/// What a report of a write of `attr` on an object of `class` that the configured `target` of
/// the contract `contract` names says: the report's target and the member it quotes. The
/// report's target names the contract, so two contracts announcing one write are two reports,
/// and two baseline entries; it stands for every original write behind it (two writes of one
/// helper are two sites).
fn reported_names(contract: &str, target: &str, class: &str, attr: &str) -> (String, String) {
    let named = super::matched_name(target, || format!("{class}.{attr}"));
    (format!("{contract}:{target}"), named)
}

/// Whether every caller path of `func` announces the unmet write `u` after calling it: each
/// project caller is an exempt writer of the contract, builds the written object (its own
/// initialization, or an instance it constructs), announces the change on every normal path
/// after the call, or has callers that do so after calling it in turn (invalidation in bulk by a
/// distant caller). The walk goes breadth first over the written object as each function sees
/// it (where it comes from, and the parameters it may be), like `MUT201`'s allowed-context walk:
/// a function without project callers ends a path unannounced, and paths that only cycle
/// announce nothing. Once every path is announced, the entries are marked that make an exempt
/// writer of each exempt caller a path ends in unannounced.
fn announced_by_callers<'i>(
    cx: &CheckContext<'i>,
    (sites, covers): (&SitesByCaller<'i>, &CoveredAfter<'i>),
    exempt: &Exemption<'_>,
    func: &FuncKey,
    u: &UnmetWrite,
) -> bool {
    let bit = 1u64 << u.contract;
    let mut exempt_callers: Vec<&FuncKey> = Vec::new();
    let start = (func.clone(), u.reach, u.obj_params);
    let mut queue = VecDeque::from([start.clone()]);
    let mut visited: FxHashSet<(FuncKey, Reach, u64)> = FxHashSet::default();
    visited.insert(start);
    let mut announced = false;
    while let Some((callee, reach, obj_params)) = queue.pop_front() {
        let callers = exempt.made.callers(cx, &callee);
        if callers.is_empty() {
            return false;
        }
        let callee_summary = cx.index.summary(&callee);
        for caller in callers {
            let exempt_caller = exempt.exempts_writer(cx, caller);
            // An exempt caller ends its paths. Its exemption allowed the write only where one
            // of its calls leaves the write unannounced, or where none runs the body: a call it
            // announces, or that builds the object, needed no exemption.
            let mut calls_announce = true;
            let mut runs = false;
            for (path, site) in sites.get(caller).into_iter().flatten() {
                // The callee's body runs here: a coroutine where it is awaited or driven, a
                // generator where it is iterated.
                if callee_summary.is_some_and(|s| body_runs_at(cx.index, site, s).is_none()) {
                    continue;
                }
                for bc in site
                    .project_callees()
                    .iter()
                    .filter(|bc| bc.callee == callee)
                {
                    runs = true;
                    // The caller builds the written object (its own initialization, or one it
                    // constructs, copies, or gets from a call): nothing to announce on this path.
                    let caller_reach = reach_across(reach, bc);
                    let caller_obj = bc.caller_params_of(obj_params);
                    let builds =
                        builds_written_object(is_initializer(caller), caller_reach, caller_obj);
                    let covered = covers.after_call(path, site, known_by(reach), bit) != 0;
                    if builds || covered {
                        announced = true;
                    } else if exempt_caller {
                        calls_announce = false;
                    } else if visited.insert((caller.clone(), caller_reach, caller_obj)) {
                        queue.push_back((caller.clone(), caller_reach, caller_obj));
                    }
                }
            }
            if exempt_caller {
                announced = true;
                if !(calls_announce && runs) {
                    exempt_callers.push(caller);
                }
            }
        }
    }
    if announced {
        exempt_callers
            .into_iter()
            .for_each(|caller| exempt.mark(cx, caller));
    }
    announced
}
