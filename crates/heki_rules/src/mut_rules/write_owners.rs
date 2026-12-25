//! Write-ownership contracts (`MUT201`, `MUT205`) over own and propagated write sites.

use super::allowed_examples::{AllowedExamples, ExampleTable, placed_functions};
use super::guarded_by::{HeldLocks, LockSpec, guards_writes};
use super::{
    AccessGroups, Accessed, AccessorWrites, Allowance, AllowanceKeys, AllowanceUses,
    ContractTarget, DelegatedReport, Delegations, Entering, FunctionMatcher, FunctionMatchers,
    Handover, Hit, InsideAllowed, MergedReports, Named, Overrides, SiteGroup, Sites, SitesByCaller,
    UnresolvedMode, WriteSiteView, access_hits, accessor_run, allows_fresh, allows_own_receiver,
    attribution, delegated_reports, escaping_for, expanded_names, external_name, hit_member_view,
    indirect_write_outside_view, initializes_itself, is_private, judged_outside_allowed,
    matched_name, member_text, named_protocols, parse_targets, project_classes, shared_text_view,
    target_hits_view, unresolved, write_attribute, write_hits,
};
use crate::{CheckContext, RuleConfigError};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::guarded::StateKey;
use heki_effect::{
    CallHop, DeclKeys, EffectSummary, EntryKey, FuncKey, NewArg, ObjectTarget, OriginSite,
    ProjectIndex, PropagatedFieldWrite, TypedFieldWriteSite, WriteKind, chain_cmp,
};
use heki_ir::small::SmallSet;
use heki_ir::walk::ReadLog;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

/// What the own sites of one write share: each class's site of a write through a protocol has
/// them (`TypedFieldWriteSite::through_protocol`).
type WriteOf<'s> = (&'s str, WriteKind, Span, &'s [Arc<CallHop>], u64);

fn write_of(site: &TypedFieldWriteSite) -> WriteOf<'_> {
    (
        &site.attr,
        site.kind,
        site.place.span,
        &site.via_chain,
        site.obj_params,
    )
}

/// The protocol each own write through a protocol-typed value among `sites` goes through.
fn protocols_written_through_own<'s>(
    cx: &CheckContext<'_>,
    sites: &'s SmallSet<TypedFieldWriteSite>,
) -> FxHashMap<WriteOf<'s>, &'s str> {
    sites
        .iter()
        .filter(|s| s.through_protocol && cx.decls.protocol_declares(&s.class_qualname, &s.attr))
        .map(|s| (write_of(s), s.class_qualname.as_str()))
        .collect()
}

/// The protocol each delegated origin write through a protocol-typed value goes through.
fn protocols_written_through_delegated<'s>(
    cx: &CheckContext<'_>,
    sites: &'s [PropagatedFieldWrite],
) -> FxHashMap<(&'s str, WriteKind, &'s OriginSite), &'s str> {
    let mut out = FxHashMap::default();
    for s in sites {
        if s.through_protocol && cx.decls.protocol_declares(&s.class_qualname, &s.attr) {
            for origin in s.origins.iter() {
                out.insert((s.attr.as_str(), s.kind, origin), s.class_qualname.as_str());
            }
        }
    }
    out
}

#[derive(PartialEq)]
pub(crate) struct OwnerRule {
    /// How a report names the contract (`heki_env::contract_label`).
    pub(crate) label: String,
    pub(crate) targets: Vec<ContractTarget>,
    /// The targets as names outside the project, by the same index (`named_part`).
    pub(crate) external: FunctionMatchers,
    pub(crate) allowance: Allowance,
    pub(crate) note: Option<String>,
    /// `fresh-objects = "allow"`: writes constructing the object they write are allowed.
    pub(crate) allow_fresh: bool,
    /// `unresolved`: whether writes heki cannot tie to a class are reported (`MUT205`).
    pub(crate) unresolved: UnresolvedMode,
}

/// A write as the ownership attribution charges it, with a target it hits.
type Written<'s, 'w, 'h> = (WriteSiteView<'w>, Hit<'s, 'h>);

impl OwnerRule {
    /// The targets the write `site` of `function` hits.
    fn written<'s, 'w, 'h>(
        &'s self,
        cx: &CheckContext<'h>,
        function: &FuncKey,
        site: WriteSiteView<'w>,
    ) -> Vec<Written<'s, 'w, 'h>>
    where
        'h: 'w,
    {
        let (class, attr) = (site.class_qualname, site.attr);
        let Some(attr) = write_attribute(cx.decls, function, class, attr, site.kind) else {
            return Vec::new();
        };
        let charged = WriteSiteView { attr, ..site };
        let hits = target_hits_view(cx, function, &self.targets, &charged);
        hits.into_iter().map(|hit| (charged, hit)).collect()
    }
}

/// The name a report of the write `site` of target `t` gives the target (`matched_name`).
fn written_member_view(
    t: &ContractTarget,
    site: &WriteSiteView<'_>,
    through: Option<(&str, &str)>,
) -> String {
    let (class, attr) = hit_member_view(t, site, through);
    matched_name(&t.text, || member_text(class, attr, t.key.as_deref()))
}

/// The holder ([`super::SiteId`]) of a write `key` makes itself in `path`. Two files of one module
/// name may each have it at one span, so the file tells apart the one no call of `key` runs.
fn holder_in(cx: &CheckContext<'_>, path: &Path, key: &FuncKey) -> String {
    match cx.index.file_of(key) == Some(path) {
        true => key.fqn(),
        false => format!("{} in {}", key.fqn(), path.display()),
    }
}

/// The `MUT201` reports of writes by name `key` makes in `path` (names outside the project and
/// module namespace names), judged where they are made and at outermost non-private callers.
fn named_writes<'c>(
    cx: &CheckContext<'c>,
    (sites, delegations): (&SitesByCaller<'_>, &Delegations),
    (rules, inside): (&[OwnerRule], &mut [Vec<InsideAllowed<'c>>]),
    (path, key, s): (&'c Path, &'c FuncKey, &EffectSummary),
    reports: &mut MergedReports<'c, usize>,
    held_locks: &std::cell::OnceCell<HeldLocks<'c>>,
) {
    let mut groups = AccessGroups::new();
    let file = &cx.index.files[path];
    let defines = cx.index.file_of(key) == Some(path);
    let accesses = file.external_accesses.get(key).into_iter().flatten();
    for a in accesses.filter(|a| a.kind.writes()) {
        for (contract, (rule, inside)) in rules.iter().zip(inside.iter_mut()).enumerate() {
            for k in access_hits(&rule.targets, &rule.external, a, true) {
                let (t, inside) = (&rule.targets[k], &mut inside[k]);
                rule.allowance.marks.judge((cx, "MUT201", key), || false);
                let named = matched_name(&t.text, || a.shown());
                let member = a.shown();
                let owner = (key.qualname == "<module>").then(|| file.class_owner_at(a.span));
                let owner = owner.flatten().unwrap_or(key);
                let walk = || {
                    let family = (&rule.allowance, &t.classes);
                    delegated_reports(cx, (sites, delegations), family, (owner, 0, 0), inside)
                };
                let lock = rule.allowance.guarded_by();
                let add = |reports: &mut MergedReports<'c, usize>, r: &DelegatedReport, sites| {
                    // The calls of a function run the one the index links its name to.
                    let runs = defines || r.chain.is_empty();
                    let held = lock.is_some_and(|lock| {
                        let locks = held_locks.get_or_init(|| HeldLocks::new(cx));
                        locks.holds_named(cx, lock, (key, s, a.span), (&r.func, &r.chain))
                    });
                    if !runs || held {
                        return;
                    }
                    let quoted = format!("`{named}`");
                    let name = Named {
                        target: &t.text,
                        named: &quoted,
                        rank: k,
                        contract,
                    };
                    let message = || {
                        let via = if r.chain.is_empty() {
                            String::new()
                        } else {
                            format!(" via `{}`", key.fqn())
                        };
                        let place = match lock {
                            Some(lock) => {
                                format!("holding no `{}`, the lock of {}", lock.text, rule.label)
                            }
                            None => (rule.allowance).where_text(
                                "write owners",
                                "forbidden writers",
                                &rule.label,
                            ),
                        };
                        let how = a.kind.describe();
                        format!("`{}` writes {quoted} ({how}){via} {place}", r.func.qualname)
                    };
                    let span = r.span(a.span);
                    let chain = || r.chain.clone();
                    let hold = lock.map(|l| format!("hold `{}`", l.text));
                    let note = rule.note.as_deref().or(hold.as_deref());
                    let n = (contract, name, Accessed::alone(&member));
                    let at = match r.chain.is_empty() {
                        true => path,
                        false => r.file(cx.index, key),
                    };
                    reports.add(
                        at,
                        &r.func,
                        span,
                        n,
                        sites,
                        note,
                        message,
                        chain,
                        &r.entering,
                    );
                };
                let group = (owner, contract, k, named.clone());
                let site = ((holder_in(cx, path, key), a.span), Accessed::alone(&member));
                groups.report(reports, group, site, walk, add);
            }
        }
    }
}

/// The `write-owners` contracts parsed (`MUT201`, `MUT205`), or the first configuration error.
pub(crate) type OwnerRules = Result<Arc<[OwnerRule]>, RuleConfigError>;

/// The `write-owners` contracts, parsed once per state of the index and the declarations, and
/// after them those over the values of a table (`HekiConfig::with_joined`).
fn owner_rules(cx: &CheckContext<'_>) -> OwnerRules {
    (cx.shared_tables().owner_rules)
        .get_or_init(|| parse_owner_rules(cx).map(Into::into))
        .clone()
}

/// Whether a `write-owners` contract naming a lock (`guarded-by`) covers a write of `state`
/// doing `written`: `EFF117` leaves the write to the contract's `MUT201`.
pub(crate) fn guarded_by_contract<'c>(
    cx: &CheckContext<'c>,
) -> impl Fn(&StateKey, &heki_effect::guarded::Written) -> bool + 'c {
    let rules = (guards_writes(cx.config, cx.selection))
        .then(|| owner_rules(cx).ok())
        .flatten();
    let (decls, own) = (cx.decls, cx.config.write_owners.len());
    move |state: &StateKey, written: &heki_effect::guarded::Written| {
        let Some(rules) = rules.as_ref() else {
            return false;
        };
        let rules = &rules[..own];
        let guarded = rules.iter().filter(|r| r.allowance.guarded_by().is_some());
        let mut targets = guarded.flat_map(|r| &r.targets);
        let key = match &written.item {
            Some(heki_kb::LiteralValue::Str(k)) => Some(k.as_str()),
            _ => None,
        };
        match state {
            StateKey::Attr { class, attr } => targets.any(|t| t.matches_entry(class, attr, key)),
            StateKey::Global(fqn) => {
                let (holder, name) = fqn.rsplit_once('.').unwrap_or(("", fqn));
                if decls.is_project_class(holder) {
                    targets.any(|t| t.matches_entry(holder, name, key))
                } else {
                    targets.any(|t| t.names_module_name(&format!("{holder}:{name}")))
                }
            }
            StateKey::Process(state) => state.attribute().is_some_and(|fqn| {
                (rules.iter().filter(|r| r.allowance.guarded_by().is_some()))
                    .any(|r| !r.external.naming_external(&fqn).is_empty())
            }),
        }
    }
}

/// Whether the check runs `code`, a rule taking the parsed `write-owners` contracts.
fn judges_write_owners(cx: &CheckContext<'_>, code: &str) -> bool {
    cx.selection.is_enabled(code) && !cx.config.write_owners.is_empty()
}

/// Parse the `write-owners` contracts before the rules run when `MUT201` or `MUT205` will take
/// them (`crate::ProjectShared`).
pub(crate) fn prepare_owner_rules(cx: &CheckContext<'_>) {
    if judges_write_owners(cx, "MUT201") || judges_write_owners(cx, "MUT205") {
        let _ = owner_rules(cx);
    }
}

fn parse_owner_rules(cx: &CheckContext<'_>) -> Result<Vec<OwnerRule>, RuleConfigError> {
    debug_assert!(
        cx.index.propagates_typed_writes(),
        "`typed_writes` decides for MUT201"
    );
    let all_classes = project_classes(cx);
    let mut rules = Vec::new();
    let escaping = std::cell::OnceCell::new();
    let contracts = (cx.config).with_joined("write-owners", |c| &c.write_owners, |r| &r.name);
    for (index, label, rule) in contracts {
        let unresolved = UnresolvedMode::named(rule.unresolved.as_deref());
        let targets = parse_targets(
            cx,
            &all_classes,
            &rule.targets,
            "write-owners",
            "write-owners.targets",
        )?;
        let external = (expanded_names(&rule.targets, &targets, external_name).into_iter())
            .map(|name| FunctionMatcher::outside_names(cx.kb, name, "write-owners.targets"))
            .collect::<Result<_, _>>()?;
        let keys = AllowanceKeys {
            allowed: (&rule.allowed_writers, "write-owners.allowed-writers"),
            forbidden: (&rule.forbidden_writers, "write-owners.forbidden-writers"),
        };
        let overrides = Overrides::Project(cx);
        let allowance = Allowance::new(&keys, overrides)?
            .with_attribution(attribution(rule.attribution.as_deref()))
            .with_own_receiver(allows_own_receiver(rule.own_receiver.as_deref()))
            .with_guarded_by(
                (rule.guarded_by.as_deref())
                    .map(|lock| {
                        LockSpec::new(lock, (&all_classes, cx.decls), ("write-owners", &rule.name))
                    })
                    .transpose()?,
            )
            .with_protocols(named_protocols(
                cx,
                &all_classes,
                &rule.allowed_protocols,
                "write-owners.allowed-protocols",
            )?)
            .with_escaping(escaping_for(cx, unresolved.is_strict(), &escaping))
            .with_marks(AllowanceUses::owner(cx, "write-owners", index));
        rules.push(OwnerRule {
            label,
            targets,
            external: FunctionMatchers::new(external, "write-owners.targets")?,
            allowance,
            note: rule.message.clone(),
            allow_fresh: allows_fresh(rule.fresh_objects.as_deref()),
            unresolved,
        });
    }
    Ok(rules)
}

/// `MUT205`: the writes of a `write-owners` contract with `unresolved = "report"` that heki
/// cannot tie to a class (`unresolved::mut205`).
pub(crate) fn mut205(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_write_owners(cx, "MUT205") {
        return Ok(());
    }
    let rules = owner_rules(cx)?;
    unresolved::mut205(cx, &rules, out);
    Ok(())
}

/// The functions doing what a `MUT201` report can show, from places their contracts allow.
pub(crate) type KeptWriteExamples = (ExampleTable<usize>, Arc<DeclKeys>);

fn write_examples<'a>(
    cx: &CheckContext<'a>,
    rules: &[OwnerRule],
    examples: &mut AllowedExamples<'a, usize>,
) {
    let allowances = rules.iter().map(|r| &r.allowance).enumerate();
    for (key, path, s, placed) in placed_functions(cx, allowances, |r| examples.wants(r)) {
        for (_, a) in cx.external_accesses(key) {
            for &r in &placed {
                let rule = &rules[r];
                for ti in access_hits(&rule.targets, &rule.external, a, true) {
                    let t = &rule.targets[ti];
                    let named = format!("`{}`", matched_name(&t.text, || a.shown()));
                    let name = Named {
                        target: &t.text,
                        named: &named,
                        rank: ti,
                        contract: r,
                    };
                    examples.add((&r, name), key, path);
                }
            }
        }
        for site in s
            .typed_field_write_sites
            .own
            .iter()
            .filter(|w| w.via_chain.is_empty())
        {
            for &r in &placed {
                let rule = &rules[r];
                if rule.allow_fresh && site.construction.is_new() {
                    continue;
                }
                let (charged, hits) = write_hits(cx, key, &rule.targets, site);
                let charged_view = WriteSiteView::of_own(&charged);
                for (ti, t, through) in hits {
                    let named = format!("`{}`", written_member_view(t, &charged_view, through));
                    let name = Named {
                        target: &t.text,
                        named: &named,
                        rank: ti,
                        contract: r,
                    };
                    examples.add((&r, name), key, path);
                }
            }
        }
    }
}

fn writer_of_chain<'k>(
    keys_by_fqn: &'k FxHashMap<String, FuncKey>,
    key: &'k FuncKey,
    via_chain: &[Arc<CallHop>],
) -> Option<&'k FuncKey> {
    match via_chain.last() {
        None => Some(key),
        Some(hop) => keys_by_fqn.get(&hop.callee),
    }
}

/// The project functions by fqn, as the hops of a chain name them.
pub(crate) fn function_keys(index: &ProjectIndex) -> FxHashMap<String, FuncKey> {
    let mut keys = FxHashMap::default();
    for file in index.files.values() {
        for k in file.local_functions.keys() {
            keys.insert(k.fqn(), k.clone());
        }
    }
    keys
}

/// The function whose code makes a write with `via_chain` and `place_span` in `key`'s summary.
pub(crate) fn write_holder_chain<'k>(
    index: &'k ProjectIndex,
    key: &'k FuncKey,
    via_chain: &[Arc<CallHop>],
    place_span: Span,
) -> (&'k FuncKey, Span) {
    let span = via_chain.first().map_or(place_span, |h| h.span);
    (index.owner_at(key, span), span)
}

/// Whether `func` keeps the accesses its code makes (and those its private callees hand it).
pub(crate) fn keeps_accesses(
    index: &ProjectIndex,
    sites: &SitesByCaller<'_>,
    func: &FuncKey,
    delegations: &Delegations,
) -> bool {
    !delegations.delegates(index, sites, func, Handover::Every)
}

/// The functions below the one holding a write on `via_chain`, outermost first.
pub(crate) fn below_on_chain_hops<'k>(
    keys_by_fqn: &'k FxHashMap<String, FuncKey>,
    via_chain: &'k [Arc<CallHop>],
) -> impl Iterator<Item = &'k FuncKey> {
    via_chain.iter().filter_map(|h| keys_by_fqn.get(&h.callee))
}

/// Whether the contracts judging an access by the call graph judge a write in `owner`.
pub(crate) fn judges_write_in_chain(
    keys_by_fqn: &FxHashMap<String, FuncKey>,
    owner: &FuncKey,
    via_chain: &[Arc<CallHop>],
    kind: WriteKind,
    keeps: impl Fn(&FuncKey) -> bool,
) -> bool {
    let below: Vec<&FuncKey> = below_on_chain_hops(keys_by_fqn, via_chain).collect();
    let on_the_way = match below.split_last() {
        Some((_, before)) if kind.through_helper() => before,
        _ => &below[..],
    };
    keeps(owner)
        && !on_the_way
            .iter()
            .any(|k| is_private(&k.qualname) && keeps(k))
}

enum SiteSource<'a, 'p> {
    Own {
        site: &'a TypedFieldWriteSite,
        protocols: &'p FxHashMap<WriteOf<'a>, &'a str>,
    },
    Delegated {
        site: &'a PropagatedFieldWrite,
        protocols: &'p FxHashMap<(&'a str, WriteKind, &'a OriginSite), &'a str>,
    },
}

#[derive(PartialEq, Eq, Hash)]
struct UnguardedKey<'c> {
    rule: usize,
    target: usize,
    class_qualname: &'c str,
    /// The place among the hits of the site.
    hit: usize,
    attr: &'c str,
    kind: WriteKind,
    key: Option<&'c str>,
    key_from: EntryKey,
    passed: bool,
    through_protocol: bool,
    fresh: bool,
    contexts: u64,
    via_escaping: bool,
    indirect_binding: (u64, u64),
    writer_host: Option<&'c FuncKey>,
    obj: ObjectTarget,
    origins: &'c [OriginSite],
}

struct JudgeState<'c> {
    keys_by_fqn: &'c FxHashMap<String, FuncKey>,
    sites: Option<Cow<'c, SitesByCaller<'c>>>,
    inside: Vec<Vec<InsideAllowed<'c>>>,
    inside_shared: Vec<Vec<InsideAllowed<'c>>>,
    no_family: FxHashSet<String>,
    held_locks: std::cell::OnceCell<HeldLocks<'c>>,
    delegations: Delegations,
    reports: MergedReports<'c, usize>,
    /// Cached `SiteGroup` per `(Arc::as_ptr(origins), access, member)` so 650 callers sharing
    /// one `Arc<Vec<OriginSite>>` reuse one group in O(1).
    origin_groups: FxHashMap<(usize, String, String), SiteGroup>,
    /// Deduplicates delegated lock variants per function for contracts without `guarded-by`.
    seen_unguarded: FxHashSet<UnguardedKey<'c>>,
    has_guarded: bool,
    /// By contract.
    accessor_writes: Vec<AccessorWrites>,
}

impl<'c> JudgeState<'c> {
    fn site_group_for(
        &mut self,
        origins: &Arc<Vec<OriginSite>>,
        filtered: Option<&[&OriginSite]>,
        reach: Accessed<'_>,
    ) -> Sites {
        match filtered {
            None => {
                let cache_key = (
                    Arc::as_ptr(origins) as usize,
                    reach.access.to_owned(),
                    reach.member.to_owned(),
                );
                let group = *self.origin_groups.entry(cache_key).or_insert_with(|| {
                    let g = self.reports.group();
                    for origin in origins.iter() {
                        self.reports.add_to_group(
                            g,
                            (origin.writer.clone(), origin.place.span),
                            reach,
                        );
                    }
                    g
                });
                Sites::Group(group)
            }
            Some(kept) => {
                let g = self.reports.group();
                for origin in kept {
                    self.reports
                        .add_to_group(g, (origin.writer.clone(), origin.place.span), reach);
                }
                Sites::Group(g)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn judge_site<'p>(
        &mut self,
        cx: &CheckContext<'c>,
        rules: &[OwnerRule],
        path: &'c Path,
        key: &'c FuncKey,
        view: WriteSiteView<'c>,
        construction: &NewArg,
        through_protocol: bool,
        place_span: Span,
        source: SiteSource<'c, 'p>,
    ) {
        let (owner, span) = write_holder_chain(cx.index, key, view.via_chain, place_span);
        let is_own_lexical =
            view.via_chain.is_empty() || view.kind.through_helper() && view.via_chain.len() == 1;
        let run = accessor_run(cx.decls, key, &view);
        let uses = cx.allowance_uses;
        let counts_places = uses.is_some_and(AllowanceUses::counts_every_place);
        for (r, rule) in rules.iter().enumerate() {
            let lexical = rule.allowance.is_lexical();
            if lexical && !is_own_lexical {
                continue;
            }
            let (judged, obj) = rule.allowance.judged_access(cx.decls, owner, view.obj);
            let mut written = rule.written(cx, key, view);
            // Assigning an attribute of a copy constructs it, changing a list it shares does not.
            let constructs = |(charged, (.., through)): &Written<'_, '_, '_>| {
                let is_new = || construction.clone().of_write(charged.kind).is_new();
                through.is_none() && rule.allow_fresh && is_new()
            };
            // The accessor holds the lock guarding a target or not: its body answers for that.
            let unlocked = rule.allowance.guarded_by().is_none();
            let run = (run.as_ref()).filter(|_| unlocked && written.iter().all(constructs));
            let by_accessor = run.map(|run| {
                let judged = |t: &ContractTarget| {
                    !counts_places && !(rule.allowance).passes_over(cx, &run.0, &t.classes)
                };
                self.accessor_writes[r].of(cx, (view.class_qualname, run), &rule.targets, judged)
            });
            for (w, answered) in by_accessor.iter().flat_map(|kept| &**kept) {
                let hits = run.map(|run| rule.written(cx, &run.0, WriteSiteView::of_own(w)));
                written.extend(
                    (hits.into_iter().flatten()).filter(|(_, (at, ..))| !answered.contains(at)),
                );
            }
            for (hit, write) in written.into_iter().enumerate() {
                if constructs(&write) {
                    continue;
                }
                let (charged, (ti, t, through)) = write;
                let (shared, family) = (through.is_some(), &t.classes);
                let builds = || !shared && initializes_itself(cx, &judged, family, obj);
                rule.allowance.marks.judge((cx, "MUT201", owner), builds);
                if self.has_guarded
                    && rule.allowance.guarded_by().is_none()
                    && let SiteSource::Delegated { site, .. } = source
                    && !self.seen_unguarded.insert(UnguardedKey {
                        rule: r,
                        target: ti,
                        class_qualname: site.class_qualname.as_str(),
                        hit,
                        attr: &site.attr,
                        kind: site.kind,
                        key: site.key.as_deref(),
                        key_from: site.key_from,
                        passed: site.passed,
                        through_protocol: site.through_protocol,
                        fresh: site.fresh,
                        contexts: site.contexts,
                        via_escaping: site.via_escaping,
                        indirect_binding: site.indirect_binding,
                        writer_host: site
                            .kind
                            .through_helper()
                            .then(|| site.via_chain.last().map(|h| &h.caller))
                            .flatten(),
                        obj: site.obj,
                        origins: site.origins.as_slice(),
                    })
                {
                    continue;
                }
                let mut filtered_origins: Option<Vec<&OriginSite>> = None;
                if through_protocol {
                    match source {
                        SiteSource::Own { site, protocols } => {
                            if protocols.get(&write_of(site)).is_some_and(|p| {
                                rule.allowance.allows_protocol(cx.decls, p, &site.attr)
                            }) {
                                continue;
                            }
                        }
                        SiteSource::Delegated { site, protocols } => {
                            let kept: Vec<&OriginSite> = site
                                .origins
                                .iter()
                                .filter(|origin| {
                                    !protocols
                                        .get(&(site.attr.as_str(), site.kind, *origin))
                                        .is_some_and(|p| {
                                            rule.allowance.allows_protocol(cx.decls, p, &site.attr)
                                        })
                                })
                                .collect();
                            if kept.is_empty() {
                                continue;
                            }
                            if kept.len() < site.origins.len() {
                                filtered_origins = Some(kept);
                            }
                        }
                    }
                }
                let mut chain: Vec<FuncKey> = vec![judged.clone().into_owned()];
                chain.extend(below_on_chain_hops(self.keys_by_fqn, view.via_chain).cloned());
                if chain.iter().any(|k| rule.allowance.allows(k))
                    || !chain.iter().any(|k| rule.allowance.in_scope(k))
                {
                    continue;
                }
                let sites: &SitesByCaller<'_> =
                    self.sites.get_or_insert_with(|| cx.sites_by_caller());
                let keeps = |k: &FuncKey| {
                    rule.allowance.escapes(k)
                        || keeps_accesses(cx.index, sites, k, &self.delegations)
                };
                let writer = writer_of_chain(self.keys_by_fqn, key, view.via_chain);
                let held = match source {
                    SiteSource::Own { site, .. } => rule.allowance.allows_holding(
                        cx,
                        || self.held_locks.get_or_init(|| HeldLocks::new(cx)),
                        (key, writer),
                        site,
                    ),
                    SiteSource::Delegated { site, .. } => rule.allowance.allows_holding_propagated(
                        cx,
                        || self.held_locks.get_or_init(|| HeldLocks::new(cx)),
                        (key, writer),
                        site,
                    ),
                };
                if !lexical
                    && !judges_write_in_chain(
                        self.keys_by_fqn,
                        owner,
                        view.via_chain,
                        view.kind,
                        keeps,
                    )
                    || !shared && rule.allowance.owns(cx, &judged, family, (obj, obj))
                    || held
                {
                    continue;
                }
                let allowed_callees = std::cell::RefCell::new(Vec::new());
                if view.kind.through_helper()
                    && !indirect_write_outside_view(cx, sites, &view, |callee| {
                        let allowed = rule.allowance.admits(callee);
                        if allowed {
                            allowed_callees.borrow_mut().push(callee.clone());
                        }
                        allowed
                    })
                {
                    (allowed_callees.into_inner().iter()).for_each(|k| rule.allowance.mark(k));
                    continue;
                }
                let (family, inside) = if shared {
                    (&self.no_family, &mut self.inside_shared[r][ti])
                } else {
                    (family, &mut self.inside[r][ti])
                };
                let entering = rule.allowance.escapes(owner).then(Entering::default);
                let entering = entering.or_else(|| {
                    judged_outside_allowed(
                        cx,
                        sites,
                        &rule.allowance,
                        family,
                        (owner, view.obj),
                        inside,
                    )
                });
                let Some(entering) = entering else {
                    continue;
                };
                let named = written_member_view(t, &charged, through);
                let member = member_text(charged.class_qualname, charged.attr, charged.key);
                let quoted = format!("`{named}`");
                let name = Named {
                    target: &t.text,
                    named: &quoted,
                    rank: ti,
                    contract: r,
                };
                let lock = rule.allowance.guarded_by();
                let hold = lock.map(|l| format!("hold `{}`", l.text));
                let reach = Accessed::of_class(&member, charged.class_qualname);
                let report_sites = match source {
                    SiteSource::Own { site, .. } => {
                        let writer_name = site
                            .via_chain
                            .last()
                            .map_or_else(|| holder_in(cx, path, key), |h| h.callee.clone());
                        Sites::One((writer_name, site.place.span))
                    }
                    SiteSource::Delegated { site, .. } => {
                        self.site_group_for(&site.origins, filtered_origins.as_deref(), reach)
                    }
                };
                self.reports.add(
                    path,
                    &judged,
                    span,
                    (r, name, reach),
                    report_sites,
                    rule.note.as_deref().or(hold.as_deref()),
                    || {
                        let via = view
                            .via_chain
                            .last()
                            .map(|h| format!(" via `{}`", h.callee))
                            .unwrap_or_default();
                        let place = if let Some(lock) = lock {
                            format!("holding no `{}`, the lock of {}", lock.text, rule.label)
                        } else {
                            rule.allowance.where_text(
                                "write owners",
                                "forbidden writers",
                                &rule.label,
                            )
                        };
                        let shares = (through.map(|h| shared_text_view(cx.decls, t, h, &charged)))
                            .unwrap_or_default();
                        let how = view.kind.describe();
                        let accessor = run.map_or_else(String::new, |(f, _)| {
                            let role = match view.kind {
                                WriteKind::AttrDelete => "deleter",
                                _ => "setter",
                            };
                            format!(", through the {role} of `{}`", f.qualname)
                        });
                        format!(
                            "`{}` writes `{named}` ({how}{accessor}){via}{shares} {place}",
                            judged.qualname,
                        )
                    },
                    || heki_effect::owned_chain(view.via_chain),
                    &entering,
                );
            }
        }
    }
}

pub(crate) fn mut201(
    cx: &CheckContext<'_>,
    out: &mut Vec<Diagnostic>,
) -> Result<(), RuleConfigError> {
    if !judges_write_owners(cx, "MUT201") {
        return Ok(());
    }
    let rules = owner_rules(cx)?;
    let rules = &rules[..cx.config.write_owners.len()];
    let keys_by_fqn = (cx.shared_tables().function_keys).get_or_init(|| function_keys(cx.index));

    let mut paths: Vec<_> = cx.index.files.keys().collect();
    paths.sort();
    let inside: Vec<Vec<InsideAllowed<'_>>> = rules
        .iter()
        .map(|r| {
            (0..r.targets.len())
                .map(|_| InsideAllowed::default())
                .collect()
        })
        .collect();
    let names_protocols = rules.iter().any(|r| r.allowance.names_protocols());
    let has_guarded = rules.iter().any(|r| r.allowance.guarded_by().is_some());
    let mut state = JudgeState {
        keys_by_fqn,
        sites: None,
        inside_shared: inside.clone(),
        inside,
        no_family: FxHashSet::default(),
        held_locks: std::cell::OnceCell::new(),
        delegations: Delegations::default(),
        reports: MergedReports::default(),
        origin_groups: FxHashMap::default(),
        seen_unguarded: FxHashSet::default(),
        has_guarded,
        accessor_writes: rules.iter().map(|_| AccessorWrites::default()).collect(),
    };
    for path in paths {
        let file = &cx.index.files[path];
        let mut funcs: Vec<_> = file.functions.iter().collect();
        funcs.sort_by(|a, b| a.0.cmp(b.0));
        for (key, s) in funcs {
            let own_protocols = if names_protocols {
                protocols_written_through_own(cx, &s.typed_field_write_sites.own)
            } else {
                FxHashMap::default()
            };
            for site in &s.typed_field_write_sites.own {
                state.judge_site(
                    cx,
                    rules,
                    path,
                    key,
                    WriteSiteView::of_own(site),
                    &site.construction,
                    site.through_protocol,
                    site.place.span,
                    SiteSource::Own {
                        site,
                        protocols: &own_protocols,
                    },
                );
            }
            if !s.typed_field_write_sites.delegated.is_empty() {
                state.seen_unguarded.clear();
                let del_protocols = if names_protocols {
                    protocols_written_through_delegated(cx, &s.typed_field_write_sites.delegated)
                } else {
                    FxHashMap::default()
                };
                let delegated = &s.typed_field_write_sites.delegated;
                let mut order: Vec<usize> = (0..delegated.len()).collect();
                if has_guarded {
                    order.sort_by(|&a, &b| {
                        delegated[a]
                            .via_chain
                            .len()
                            .cmp(&delegated[b].via_chain.len())
                            .then_with(|| {
                                chain_cmp(&delegated[a].via_chain, &delegated[b].via_chain)
                            })
                    });
                }
                for idx in order {
                    let site = &delegated[idx];
                    let place_span = site
                        .origins
                        .first()
                        .map_or(Span { start: 0, end: 0 }, |o| o.place.span);
                    state.judge_site(
                        cx,
                        rules,
                        path,
                        key,
                        WriteSiteView::of_propagated(site),
                        &site.construction,
                        site.through_protocol,
                        place_span,
                        SiteSource::Delegated {
                            site,
                            protocols: &del_protocols,
                        },
                    );
                }
            }
            let named = file.external_accesses.get(key);
            if named.is_some_and(|accesses| accesses.iter().any(|a| a.kind.writes())) {
                let sites: &SitesByCaller<'_> =
                    state.sites.get_or_insert_with(|| cx.sites_by_caller());
                named_writes(
                    cx,
                    (sites, &state.delegations),
                    (rules, &mut state.inside),
                    (path, key, s),
                    &mut state.reports,
                    &state.held_locks,
                );
            }
        }
    }
    state
        .reports
        .emit(cx, ("MUT201", "allowed writers"), out, |examples| {
            let (found, reads) = (cx.shared_tables().write_examples).get_or_init(|| {
                ReadLog::isolated(cx.decls, || {
                    AllowedExamples::every(|every| write_examples(cx, rules, every))
                })
            });
            ReadLog::replay(cx.decls, Arc::clone(reads));
            examples.take_from(found);
        });

    Ok(())
}
