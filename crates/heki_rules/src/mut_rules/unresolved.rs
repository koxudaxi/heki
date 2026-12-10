//! The strict modes of the ownership contracts (`unresolved = "report"`): `MUT205`
//! (`unresolved-guarded-write`, `write-owners`), `MUT206` (`unresolved-guarded-read`,
//! `read-owners`), and `MUT207` (`unresolved-guarded-call`, `call-owners`). `MUT201`, `MUT203`,
//! and `MUT204` report the accesses they can tie to a target class; these rules count the ones
//! they cannot: an attribute or method named like a target, accessed on an object of unknown
//! class (a parameter no caller types, a loop variable, an untyped call result, `Any`, a
//! protocol whose implementations heki cannot list), and an attribute name computed at run time
//! written on an instance of a target class or on an object of unknown class. Each is one
//! finding at the access, so a baseline
//! ratchets them down as annotations and refactorings make the accesses visible to the typed
//! rules.

use super::call_owners::CallOwnerRule;
use super::{
    Allowance, AllowedExamples, ClassMembers, ContractTarget, FamilyMembers, MemberNames,
    Membership, MergedReports, Named, NamedMembers, OwnerRule, ReadOwnerRule, UnresolvedMode,
    placed_functions, project_classes, runs_inside_allowed, write_hits,
};
use crate::{CheckContext, SitesByCaller};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::{Access, Construction, FuncKey, Unresolved, WriteKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::path::Path;

pub(super) fn mut205(
    cx: &CheckContext<'_>,
    rules: &[OwnerRule],
    named: &NamedMembers<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let strict = strict_rules(rules, |r| r.unresolved.is_strict());
    if strict.is_empty() {
        return;
    }
    let sites = cx.sites_by_caller();
    let mut classified: Classified<'_, &Unresolved> = Classified::default();
    // An attribute on an object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    // The classes of every target of each rule, the family of a computed name on an object of
    // unknown class, built once per rule.
    let mut every_family: Vec<Option<FxHashSet<String>>> = vec![None; strict.len()];
    // Found once per rule, whether a key, and name rather than once per write.
    let mut unlisted_by_key: UnlistedByKey<'_> = FxHashMap::default();
    // By the place of a target's contract in `rules` and its place there, as `named` keeps them.
    let globs = std::cell::RefCell::new(GlobFamilies::default());
    let membership = |at: (usize, usize), t: &ContractTarget, member: &str| {
        let family = t.classes.iter().map(String::as_str);
        globs.borrow_mut().of(cx, at, family).membership(member)
    };
    // Whether a write of an attribute name on an object of unknown class may be one of the
    // targets it hits ([`unique_to`]), by rule and name.
    let mut unique: FxHashMap<(usize, &str), bool> = FxHashMap::default();
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for w in &s.unresolved_write_sites {
            for (r, &(contract, rule)) in strict.iter().enumerate() {
                let hits: Vec<_> = (rule.targets.iter().enumerate())
                    .filter(|(k, t)| {
                        t.may_write_unresolved(&w.what, |attr| membership((contract, *k), t, attr))
                    })
                    .map(|(_, t)| t)
                    .collect();
                // Of a name a project class outside the targets' families has too, `MUT201`
                // reports a caller handing the write an instance of a target's class.
                if let Unresolved::Receiver(attr) = &w.what
                    && !hits.is_empty()
                    && !*unique.entry((r, attr.as_str())).or_insert_with(|| {
                        let in_family = |c: &str| hits.iter().any(|t| t.classes.contains(c));
                        unique_to(
                            rule.unresolved,
                            &mut globs.borrow_mut(),
                            cx,
                            (attr, true),
                            in_family,
                        )
                    })
                {
                    continue;
                }
                let unlisted = match &w.what {
                    Unresolved::Receiver(attr) if hits.is_empty() => unlisted_by_key
                        .entry((r, w.kind == WriteKind::DictDirect, attr.as_str()))
                        .or_insert_with(|| {
                            let mut family = |at, t: &ContractTarget| membership(at, t, attr);
                            let classes =
                                unlisted_key_classes(rule, named, w.kind, attr, &mut family)?;
                            let mut globs = globs.borrow_mut();
                            let ours = |c: &str| classes.contains(c);
                            let unique =
                                unique_to(rule.unresolved, &mut globs, cx, (attr, false), ours);
                            Some((classes, unique))
                        })
                        .as_ref(),
                    _ => None,
                };
                // Likewise of a member no target names that another project class has, or that
                // none of the classes it would be new to has.
                if hits.is_empty() && unlisted.is_none_or(|&(_, unique)| !unique)
                    || rule.allow_fresh && w.construction == Construction::Yes
                {
                    continue;
                }
                // Asked for a write the rule judges only: it marks the protocol's entries.
                if let Unresolved::Receiver(attr) = &w.what
                    && through_allowed_protocol(cx, &rule.allowance, w.protocol.as_deref(), attr)
                {
                    continue;
                }
                let writes_target = |class: &str| hits.iter().any(|t| t.classes.contains(class));
                // A computed name may be a class's own initialization (`setattr(self, name, v)`
                // in `__init__`, also through a helper it hands `self` to), as for `MUT201`: of
                // a class of the targets it may write, every target for an object of unknown
                // class. An attribute or an item on an object of unknown class is tied to the
                // classes its callers bind, which `MUT201` reports at those callers. A computed
                // name on an object of unknown class is tied to the other classes its callers
                // bind; `MUT201` sees no name at a caller binding a target class, so such a caller
                // leaves the write to this rule. A member no target names is new to the
                // classes `unlisted` holds: a caller handing one of them to a helper that never
                // sees its class is reported by `MUT201` when the helper writes the member
                // (`caller_reports`), so only another caller leaves the write to this rule,
                // and a class's own initialization through the helper stays allowed.
                let may_get_key = |class: &str| unlisted.is_some_and(|(u, _)| u.contains(class));
                // `MUT201` reports an attribute or a key a helper that never sees the class
                // writes at the caller handing it an instance: that write is not reported again.
                // It judges the caller's write as an attribute write through the helper, which
                // a name the class or a base declares leaves unreported
                // ([`NamedMembers::lists_attr`]), also for a `__dict__` key this rule judges
                // by the targets' names alone.
                let reported_on = |class: &str, attr: &str| !named.lists_attr(class, attr);
                let caller_reports = match &w.what {
                    Unresolved::Receiver(attr) if rule.report_unlisted_attrs => {
                        Some((attr.as_str(), &reported_on as &dyn Fn(&str, &str) -> bool))
                    }
                    _ => None,
                };
                let name_family;
                let (family, callers): (&FxHashSet<String>, _) = match (&w.what, unlisted) {
                    (_, Some((classes, _))) => (
                        classes,
                        Callers::LeaveUncovered(&may_get_key, caller_reports),
                    ),
                    (Unresolved::Name(_) | Unresolved::Existing(_), None) => {
                        name_family = families(&hits);
                        (&name_family, Callers::Ignored)
                    }
                    (Unresolved::Receiver(_) | Unresolved::Items(_), None) => {
                        (&no_class, Callers::TieEveryClass)
                    }
                    // The module is named, no caller binds it.
                    (Unresolved::Module(_), None) => (&no_class, Callers::Ignored),
                    // No caller decides a name of a module: the write names it, or none.
                    (Unresolved::AnyModule(_), None) => (&no_class, Callers::Ignored),
                    (Unresolved::Anything, None) => (
                        every_family[r].get_or_insert_with(|| families(&hits)),
                        Callers::LeaveTargetClasses(&writes_target),
                    ),
                };
                let owner = cx.index.owner_at(key, w.span);
                let access = Unseen {
                    func: owner,
                    obj: w.obj_params,
                };
                let counts = *classified
                    .entry((r, owner, w.obj_params, &w.what))
                    .or_insert_with(|| access.counts(cx, &sites, &rule.allowance, family, callers));
                if !counts {
                    continue;
                }
                let target = match &w.what {
                    Unresolved::Receiver(attr) => attr.clone(),
                    Unresolved::Name(class) | Unresolved::Existing(class) => {
                        cx.decls.class_qualname(class).unwrap_or(class).to_owned()
                    }
                    Unresolved::Anything => "*".to_owned(),
                    Unresolved::Items(_) => heki_effect::ITEMS_ATTR.to_owned(),
                    Unresolved::Module(module) => format!("{module}:*"),
                    Unresolved::AnyModule(name) => name.clone().unwrap_or_else(|| "*".to_owned()),
                };
                let guarded = match unlisted {
                    Some((classes, _)) => listed(
                        new_key_targets(cx, classes, &target)
                            .iter()
                            .map(String::as_str),
                    ),
                    None => listed(hits.iter().map(|t| t.text.as_str())),
                };
                let what = match &w.what {
                    Unresolved::Receiver(attr) if unlisted.is_some() => format!(
                        "writes `{attr}` ({}){} on an object of unknown class",
                        w.kind.describe(),
                        super::unlisted_member(w.kind)
                    ),
                    Unresolved::Receiver(attr) => format!(
                        "writes `{attr}` ({}) on an object of unknown class",
                        w.kind.describe()
                    ),
                    Unresolved::Name(_) | Unresolved::Existing(_) => format!(
                        "writes an attribute named at run time ({}) on `{target}`",
                        w.kind.describe()
                    ),
                    Unresolved::Anything => format!(
                        "writes an attribute named at run time ({}) on an object of unknown class",
                        w.kind.describe()
                    ),
                    Unresolved::Items(_) => format!(
                        "changes an item ({}) of an object of unknown class",
                        w.kind.describe()
                    ),
                    Unresolved::Module(module) => format!(
                        "writes a name named at run time ({}) in module `{module}`",
                        w.kind.describe()
                    ),
                    Unresolved::AnyModule(Some(name)) => format!(
                        "writes `{name}` ({}) in a module heki cannot name",
                        w.kind.describe()
                    ),
                    Unresolved::AnyModule(None) => format!(
                        "writes a name named at run time ({}) in a module heki cannot name",
                        w.kind.describe()
                    ),
                };
                let judged = rule.allowance.judged(cx.decls, owner);
                add(
                    cx,
                    &mut reports,
                    contract,
                    (key, &judged, w.span),
                    &target,
                    rule.note.as_deref(),
                    || {
                        format!(
                            "`{}` {what} {}: heki cannot tell whether it writes {guarded}",
                            judged.qualname,
                            rule.allowance.where_text(
                                "write owners",
                                "forbidden writers",
                                &rule.label
                            )
                        )
                    },
                );
            }
        }
    }
    reports.emit(cx, ("MUT205", "allowed writers"), out, |examples| {
        let allowances = strict.iter().map(|&(c, r)| (c, &r.allowance));
        for (key, path, s, placed) in placed_functions(cx, allowances, |_| true) {
            for w in s
                .typed_field_write_sites
                .iter()
                .filter(|w| w.via_chain.is_empty())
            {
                for &contract in &placed {
                    let rule = &rules[contract];
                    if rule.allow_fresh && w.construction == Construction::Yes {
                        continue;
                    }
                    // Named as the attribution charges the write.
                    let (charged, hits) = write_hits(cx.decls, key, &rule.targets, w);
                    if !hits.is_empty() {
                        add_example(examples, contract, &charged.attr, (key, path));
                    }
                }
            }
        }
    });
}

/// The classes of `rule`'s targets that the attribute or constant `__dict__` key `key`, written
/// on an object of unknown class by a write of `kind`, would be a new member of
/// (`unlisted-attributes`, `unlisted-dict-keys`): those the rule reports such a write on that do
/// not list it ([`NamedMembers::lists_on_unknown`], `family` telling what a target's class
/// family has of the key), as `MUT201` judges a typed object. `None` when there is no such
/// class.
fn unlisted_key_classes(
    rule: &OwnerRule,
    named: &NamedMembers<'_>,
    kind: WriteKind,
    key: &str,
    family: &mut impl FnMut((usize, usize), &ContractTarget) -> Membership,
) -> Option<FxHashSet<String>> {
    let classes: FxHashSet<String> = (rule.targets.iter())
        .flat_map(|t| &t.classes)
        .filter(|c| rule.reports_unlisted(kind, c) && !named.lists_on_unknown(kind, c, key, family))
        .cloned()
        .collect();
    (!classes.is_empty()).then_some(classes)
}

/// `Class.key` for each of `classes` that inherits from none of the others (a subclass's key is
/// one of its base's too), sorted: what a write of the new key `key` may be, as `MUT201` names
/// it on a typed object.
fn new_key_targets(cx: &CheckContext<'_>, classes: &FxHashSet<String>, key: &str) -> Vec<String> {
    let mut out: Vec<String> = (classes.iter())
        .filter(|c| (cx.decls.ancestors_of(c).iter()).all(|base| !classes.contains(base.as_str())))
        .map(|c| format!("{c}.{key}"))
        .collect();
    out.sort();
    out
}

/// The classes `targets` cover: their class families together.
fn families(targets: &[&ContractTarget]) -> FxHashSet<String> {
    targets
        .iter()
        .flat_map(|t| t.classes.iter().cloned())
        .collect()
}

/// The classes an attribute or a `__dict__` key no target of a rule names may be new members of
/// on an object of unknown class ([`unlisted_key_classes`]), and whether the name is theirs only
/// ([`unique_to`]), by the rule, whether a key, and the name.
type UnlistedByKey<'k> = FxHashMap<(usize, bool, &'k str), Option<(FxHashSet<String>, bool)>>;

/// The targets of a rule an access of an attribute name on an object of unknown class may be
/// one of ([`ContractTarget::matches_on_unknown`]), the classes they cover, and whether an object
/// of unknown class may be one of them: one has the name ([`Membership::Has`]) rather than only
/// an instance of its classes holding it, and under `"unique"` no project class outside them has
/// it too ([`unique_to`]).
type MatchedTargets<'r> = (Vec<&'r ContractTarget>, FxHashSet<&'r str>, bool);

/// The places of the targets of a `call-owners` rule a call of a method name on an object of
/// unknown class may be one of, and the places of those of them having the name
/// ([`Membership::Has`]) when an object of unknown class may be one of them ([`unique_to`]).
type MatchedPatterns = (Vec<usize>, Vec<usize>);

/// Whether an access is a finding of a strict rule ([`Unseen::counts`]), by the rule, the
/// function, the parameters its object may be, and what is accessed (`N`: the name read or
/// called, the attribute or class written, which decides the targets it matches): the accesses
/// of one name in one function share it, and each would walk the same callers.
type Classified<'k, N> = FxHashMap<(usize, &'k FuncKey, u64, N), bool>;

/// `MUT206`: reads of an attribute named like a target of a strict `read-owners` contract on
/// an object of unknown class.
pub(super) fn mut206(
    cx: &CheckContext<'_>,
    rules: &[ReadOwnerRule<'_>],
    out: &mut Vec<Diagnostic>,
) {
    let strict = strict_rules(rules, |r| r.unresolved.is_strict());
    if !cx.selection.is_enabled("MUT206") || strict.is_empty() {
        return;
    }
    let sites = cx.sites_by_caller();
    // An object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    // The targets of each rule an attribute name matches, and the classes they cover, found once
    // per rule and name rather than once per read.
    let mut matched: FxHashMap<(usize, &str), MatchedTargets<'_>> = FxHashMap::default();
    let mut globs = GlobFamilies::default();
    let mut classified: Classified<'_, &str> = Classified::default();
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for a in &s.unresolved_access_sites {
            let Access::Read(kind) = a.access else {
                continue;
            };
            for (r, &(contract, rule)) in strict.iter().enumerate() {
                let (hits, family, named) =
                    matched.entry((r, a.name.as_str())).or_insert_with(|| {
                        let mut named = false;
                        let hits: Vec<&ContractTarget> = (rule.targets.iter().enumerate())
                            .filter(|(k, t)| {
                                let membership = t.matches_on_unknown(&a.name, || {
                                    let family = t.classes.iter().map(String::as_str);
                                    globs.of(cx, (r, *k), family).membership(&a.name)
                                });
                                named |= membership == Membership::Has;
                                membership != Membership::Lacks
                            })
                            .map(|(_, t)| t)
                            .collect();
                        let family: FxHashSet<&str> = hits
                            .iter()
                            .flat_map(|t| t.classes.iter().map(String::as_str))
                            .collect();
                        let named = named
                            && unique_to(rule.unresolved, &mut globs, cx, (&a.name, true), |c| {
                                family.contains(c)
                            });
                        (hits, family, named)
                    });
                let reads_target = |class: &str| family.contains(class);
                let owner = cx.index.owner_at(key, a.span);
                let access = Unseen {
                    func: owner,
                    obj: a.obj_params,
                };
                let callers = Callers::of_targets(*named, &reads_target);
                // Asked for a read of a target only: it marks the protocol's entries.
                if hits.is_empty()
                    || through_allowed_protocol(cx, &rule.allowance, a.protocol.as_deref(), &a.name)
                    || !*classified
                        .entry((r, owner, a.obj_params, a.name.as_str()))
                        .or_insert_with(|| {
                            access.counts(cx, &sites, &rule.allowance, &no_class, callers)
                        })
                {
                    continue;
                }
                let guarded = listed(hits.iter().map(|t| t.text.as_str()));
                let judged = rule.allowance.judged(cx.decls, owner);
                add(
                    cx,
                    &mut reports,
                    contract,
                    (key, &judged, a.span),
                    &a.name,
                    rule.note,
                    || {
                        format!(
                            "`{}` reads `{}` ({}) on an object of unknown class {}: heki cannot tell whether it reads {guarded}",
                            judged.qualname,
                            a.name,
                            kind.describe(),
                            rule.allowance.where_text(
                                "read owners",
                                "forbidden readers",
                                &rule.label
                            )
                        )
                    },
                );
            }
        }
    }
    reports.emit(cx, ("MUT206", "allowed readers"), out, |examples| {
        let allowances = strict.iter().map(|&(c, r)| (c, &r.allowance));
        for (key, path, s, placed) in placed_functions(cx, allowances, |_| true) {
            let own = s.typed_field_read_sites.iter();
            for read in own.filter(|r| r.counts_for_contracts()) {
                // The protocol test of the read, asked once ([`ContractTarget::matches_read`]).
                let through = std::cell::OnceCell::new();
                for &contract in &placed {
                    let hits =
                        |t: &ContractTarget| t.matches_read_through(cx.decls, read, &through);
                    if rules[contract].targets.iter().any(hits) {
                        add_example(examples, contract, &read.attr, (key, path));
                    }
                }
            }
        }
    });
}

/// `MUT207`: calls of a method named like a target of a strict `call-owners` contract on an
/// object of unknown class.
pub(super) fn mut207(
    cx: &CheckContext<'_>,
    rules: &[CallOwnerRule<'_>],
    out: &mut Vec<Diagnostic>,
) {
    let strict = strict_rules(rules, |r| r.unresolved.is_strict());
    if !cx.selection.is_enabled("MUT207") || strict.is_empty() {
        return;
    }
    let sites = cx.sites_by_caller();
    // An object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    let mut classified: FxHashMap<(usize, &FuncKey, u64, &str), Vec<usize>> = FxHashMap::default();
    // The targets of each rule a method name matches, found once per rule and name.
    let mut matched: FxHashMap<(usize, &str), MatchedPatterns> = FxHashMap::default();
    let mut globs = GlobFamilies::default();
    let mut every_class: Option<Vec<String>> = None;
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for a in s
            .unresolved_access_sites
            .iter()
            .filter(|a| a.access == Access::Call)
        {
            for (r, &(contract, rule)) in strict.iter().enumerate() {
                let (hits, named) = matched.entry((r, a.name.as_str())).or_insert_with(|| {
                    let mut matching = (Vec::new(), Vec::new());
                    let patterns = (rule.targets.patterns.iter().enumerate())
                        .filter(|(_, p)| !p.names_every_callee() && !p.names_any_receiver());
                    for (i, p) in patterns {
                        let membership = p.name.matches_on_unknown(&a.name, || {
                            // A text naming no class names members of any.
                            let family: Box<dyn Iterator<Item = &str>> = if p.name.names_any_class()
                            {
                                let every = every_class.get_or_insert_with(|| {
                                    project_classes(cx).iter().map(|c| c.fqn.clone()).collect()
                                });
                                Box::new(every.iter().map(String::as_str))
                            } else {
                                Box::new(p.family().iter().map(String::as_str))
                            };
                            globs.of(cx, (r, i), family).membership(&a.name)
                        });
                        if membership != Membership::Lacks {
                            matching.0.push(i);
                        }
                        if membership == Membership::Has {
                            matching.1.push(i);
                        }
                    }
                    let patterns = || matching.0.iter().map(|&i| &rule.targets.patterns[i]);
                    // A text naming no class names members of any: no class is outside it.
                    let in_family = |c: &str| {
                        patterns().any(|p| p.name.names_any_class() || p.family().contains(c))
                    };
                    if !matching.1.is_empty()
                        && !unique_to(rule.unresolved, &mut globs, cx, (&a.name, true), in_family)
                    {
                        matching.1.clear();
                    }
                    matching
                });
                // Asked for a call of a target only: it marks the protocol's entries.
                if hits.is_empty()
                    || through_allowed_protocol(cx, &rule.allowance, a.protocol.as_deref(), &a.name)
                {
                    continue;
                }
                let owner = cx.index.owner_at(key, a.span);
                let access = Unseen {
                    func: owner,
                    obj: a.obj_params,
                };
                // The targets the call may reach that the contract does not allow it to: each
                // group is judged on its own, as a contract of just that group would judge it.
                let counted = classified
                    .entry((r, owner, a.obj_params, a.name.as_str()))
                    .or_insert_with(|| {
                        let mut counted = Vec::new();
                        for group in rule.target_groups(hits) {
                            let calls_target = |class: &str| {
                                group
                                    .iter()
                                    .any(|&i| rule.targets.calls_on(cx, i, class, &a.name))
                            };
                            let named = group.iter().any(|i| named.contains(i));
                            let callers = Callers::of_targets(named, &calls_target);
                            let allowance = rule.allowance_for(group);
                            if access.counts(cx, &sites, &allowance, &no_class, callers) {
                                counted.extend_from_slice(group);
                            }
                        }
                        counted
                    });
                if counted.is_empty() {
                    continue;
                }
                let guarded = listed(
                    counted
                        .iter()
                        .map(|&i| rule.targets.patterns[i].text.as_str()),
                );
                let judged = rule.allowance.judged(cx.decls, owner);
                add(
                    cx,
                    &mut reports,
                    contract,
                    (key, &judged, a.span),
                    &a.name,
                    rule.note,
                    || {
                        format!(
                            "`{}` calls `{}` on an object of unknown class {}: heki cannot tell whether it calls {guarded}",
                            judged.qualname,
                            a.name,
                            rule.allowance.where_text(
                                "call owners",
                                "forbidden callers",
                                &rule.label
                            )
                        )
                    },
                );
            }
        }
    }
    reports.emit(cx, ("MUT207", "allowed callers"), out, |examples| {
        let allowances = strict.iter().map(|&(c, r)| (c, &r.allowance));
        for (key, path, _, placed) in placed_functions(cx, allowances, |_| true) {
            for &(_, site) in sites.get(key).into_iter().flatten() {
                for &contract in &placed {
                    let rule = &rules[contract];
                    let called = rule.targets.called(cx.decls, site).into_iter().flatten();
                    for callee in called.flat_map(|i| rule.targets.called_at(i, site)) {
                        let method = callee.rsplit('.').next().unwrap_or(&callee);
                        add_example(examples, contract, method, (key, path));
                    }
                }
            }
        }
    });
}

/// The member names of the class families of the glob targets of strict rules
/// ([`ClassMembers::of_family`]), found the first time an access on an object of unknown class
/// needs a target's, by target (the rule and the target's place in it).
#[derive(Default)]
pub(crate) struct GlobFamilies<'a> {
    members: Option<ClassMembers<'a>>,
    families: FxHashMap<(usize, usize), FamilyMembers<'a>>,
    /// The classes having each member name, found the first time a rule with
    /// `unresolved = "unique"` asks ([`Self::only_family_has`]).
    names: Option<MemberNames<'a>>,
}

impl<'a> GlobFamilies<'a> {
    pub(crate) fn of<'f>(
        &mut self,
        cx: &CheckContext<'a>,
        target: (usize, usize),
        family: impl Iterator<Item = &'f str>,
    ) -> &FamilyMembers<'a> {
        let members = self
            .members
            .get_or_insert_with(|| ClassMembers::new(cx.index));
        self.families
            .entry(target)
            .or_insert_with(|| members.of_family(cx.decls, family))
    }

    /// Whether the member `name` is only of the project classes `in_family` takes
    /// ([`MemberNames::only_family_has`]).
    pub(crate) fn only_family_has(
        &mut self,
        cx: &CheckContext<'a>,
        (name, named): (&str, bool),
        in_family: impl Fn(&str) -> bool,
    ) -> bool {
        let members = self
            .members
            .get_or_insert_with(|| ClassMembers::new(cx.index));
        let names =
            (self.names).get_or_insert_with(|| MemberNames::new(cx.index, cx.decls, members));
        names.only_family_has(name, named, in_family)
    }
}

/// Whether an access of `name` on an object of unknown class may be one of the targets whose
/// families `in_family` takes, under a rule's `unresolved` mode: under `"unique"`, only when no
/// project class outside them has the name too, and for a name no target names (`named` false,
/// a member new to their classes), only when one of their classes has it. Else the object may be
/// an instance of another class, or of no project class at all, and only a path of callers
/// binding it to an instance of a target's class makes the access one of a target.
fn unique_to<'a>(
    mode: UnresolvedMode,
    globs: &mut GlobFamilies<'a>,
    cx: &CheckContext<'a>,
    (name, named): (&str, bool),
    in_family: impl Fn(&str) -> bool,
) -> bool {
    mode != UnresolvedMode::Unique || globs.only_family_has(cx, (name, named), in_family)
}

/// Whether `allowance` allows an access of `member` through an object typed with `protocol`
/// although its class is unknown ([`heki_effect::UnresolvedAccessSite::protocol`]), as through
/// a value of the protocol whose class heki knows ([`Allowance::allows_protocol`]).
fn through_allowed_protocol(
    cx: &CheckContext<'_>,
    allowance: &Allowance,
    protocol: Option<&str>,
    member: &str,
) -> bool {
    protocol.is_some_and(|p| allowance.allows_protocol(cx.decls, p, member))
}

/// The rules of `rules` that `strict` holds for, each with its contract's place in the
/// configuration ([`Diagnostic::contracts`]).
fn strict_rules<R>(rules: &[R], strict: impl Fn(&R) -> bool) -> Vec<(usize, &R)> {
    rules
        .iter()
        .enumerate()
        .filter(|(_, r)| strict(r))
        .collect()
}

/// One report at the access `accessor` makes at `span`, judged in `key`, its target the name
/// accessed (or the class written), of the contract at `contract` in the configuration.
fn add<'u>(
    cx: &CheckContext<'u>,
    reports: &mut MergedReports<'u>,
    contract: usize,
    (accessor, key, span): (&FuncKey, &FuncKey, Span),
    target: &str,
    note: Option<&str>,
    message: impl FnOnce() -> String,
) {
    let file = cx.index.file_of(accessor).expect("summarized");
    let quoted = format!("`{target}`");
    let name = Named {
        target,
        named: &quoted,
        rank: 0,
        contract,
    };
    reports.add(
        file,
        key,
        span,
        (target.to_owned(), name),
        (key.fqn(), span),
        note,
        message,
        Vec::new,
    );
}

/// Record that `func`, defined in `path`, accesses `name` from a place `contract` allows: a
/// function a report of an access of `name` on an object of unknown class names ([`add`]).
fn add_example<'a>(
    examples: &mut AllowedExamples<'a, String>,
    contract: usize,
    name: &str,
    (func, path): (&'a FuncKey, &'a Path),
) {
    let quoted = format!("`{name}`");
    let named = Named {
        target: name,
        named: &quoted,
        rank: 0,
        contract,
    };
    examples.add((&name.to_owned(), named), func, path);
}

/// `a`, `a` and `b`, `a`, `b` and 3 more.
fn listed<'t>(texts: impl Iterator<Item = &'t str>) -> String {
    let all: Vec<String> = texts.map(|t| format!("`{t}`")).collect();
    match all.len() {
        1 => all[0].clone(),
        2 => format!("{} or {}", all[0], all[1]),
        n => format!("{}, {}, or {} more", all[0], all[1], n - 2),
    }
}

/// What the callers binding a parameter tell about an access to its object.
#[derive(Clone, Copy)]
enum Callers<'f> {
    /// Nothing: the access is the function's own.
    Ignored,
    /// A write: an object of a known class ties it to that class, and `MUT201` reports the
    /// caller.
    TieEveryClass,
    /// A read or a call, which `MUT203` / `MUT204` do not follow into a parameter heki cannot
    /// type: an object of a class this accepts (one whose access may be of a target) leaves
    /// the access to the strict rule, one of another known class ties it.
    LeaveTargetClasses(&'f dyn Fn(&str) -> bool),
    /// A write of the attribute or key `.1` that no target names, when `unlisted-attributes` judges it: an object of a class this
    /// accepts leaves it to this rule unless the helper's callee chain writes that member and
    /// `MUT201` reports it on the class (`.1`'s test), an object of another known class ties it.
    LeaveUncovered(&'f dyn Fn(&str) -> bool, Option<ReportedAtCaller<'f>>),
    /// A read or a call of a name the targets' classes do not have but an instance of them may
    /// hold ([`Membership::May`]): only an object of a class this accepts, which a caller binds,
    /// makes it one of a target. An object of unknown class does not.
    BindTargetClasses(&'f dyn Fn(&str) -> bool),
}

impl<'f> Callers<'f> {
    /// The callers of a read or a call that may be one of targets of the classes `accepts`
    /// takes: `named` when one of the targets has the name, else only an instance of their
    /// classes may hold it.
    fn of_targets(named: bool, accepts: &'f dyn Fn(&str) -> bool) -> Self {
        if named {
            Self::LeaveTargetClasses(accepts)
        } else {
            Self::BindTargetClasses(accepts)
        }
    }
}

/// An access heki cannot tie to a class: in `func`, to the object of its parameters `obj`
/// (none: not a parameter on every path).
struct Unseen<'k> {
    func: &'k FuncKey,
    obj: u64,
}

impl Unseen<'_> {
    /// Whether the access is a finding of the strict rule, under `MUT201`'s rules for what is
    /// allowed: allowed functions and exempt methods, `forbidden-*`, a class's own
    /// initialization (of `family`, through the helpers it passes `self` to too), an access
    /// through the method's own receiver with `own-receiver = "allow"`, a function
    /// that only runs inside allowed functions (not with `attribution = "lexical"`, which judges
    /// the function holding the access), and what the callers bind to the object.
    fn counts(
        &self,
        cx: &CheckContext<'_>,
        sites: &SitesByCaller<'_>,
        allowance: &Allowance,
        family: &FxHashSet<String>,
        callers: Callers<'_>,
    ) -> bool {
        let (judged, obj) = allowance.judged_access(cx.decls, self.func, self.obj);
        if allowance.allows(&judged)
            || !allowance.in_scope(&judged)
            || allowance.owns(cx, &judged, family, (obj, obj))
            || runs_inside_allowed(cx, sites, allowance, family, &judged, obj)
        {
            return false;
        }
        let (leave, reported_at_caller, unknown) = match callers {
            Callers::Ignored => return true,
            Callers::TieEveryClass => (None, None, true),
            Callers::LeaveTargetClasses(accepts) => (Some(accepts), None, true),
            Callers::LeaveUncovered(accepts, member) => (Some(accepts), member, true),
            Callers::BindTargetClasses(accepts) => (Some(accepts), None, false),
        };
        if self.obj == 0 {
            return unknown;
        }
        let ends = Ends {
            leave,
            reported_at_caller,
            unknown,
        };
        unknown_above(cx, sites, allowance, self.func, self.obj, ends)
    }
}

/// A member a helper writes and whether `MUT201` reports its write through the helper at a
/// caller handing it an instance of a class (by the class and the member).
type ReportedAtCaller<'f> = (&'f str, &'f dyn Fn(&str, &str) -> bool);

/// What ends a path of callers in a finding ([`unknown_above`]).
struct Ends<'f> {
    /// An instance of a class this accepts.
    leave: Option<&'f dyn Fn(&str) -> bool>,
    /// The member whose write through the callee `MUT201` reports at a caller binding an
    /// instance of a class the test accepts, which ends no path in a finding.
    reported_at_caller: Option<ReportedAtCaller<'f>>,
    /// An object of unknown class.
    unknown: bool,
}

/// Whether the object of `func`'s parameters `obj` comes, on some path of project callers
/// (outside the contract's allowed functions, unless it judges lexically), from an object heki
/// cannot rule out (`ends`): one of
/// unknown class (a caller passes one that is not its own parameter, typed with a protocol
/// whose implementations heki cannot list, or the path ends in a function without project
/// callers), or an instance of a class `ends.leave` accepts. Arguments of other project classes
/// end a path.
fn unknown_above(
    cx: &CheckContext<'_>,
    sites: &SitesByCaller<'_>,
    allowance: &Allowance,
    func: &FuncKey,
    obj: u64,
    ends: Ends<'_>,
) -> bool {
    let mut queue = VecDeque::from([(func.clone(), obj)]);
    let mut visited: FxHashSet<(FuncKey, u64)> = FxHashSet::default();
    visited.insert((func.clone(), obj));
    // The allowed callers paths end in, marked once no path ends in a finding.
    let mut allowed_on_paths: Vec<&FuncKey> = Vec::new();
    while let Some((callee, obj)) = queue.pop_front() {
        let Some(callers) = cx
            .index
            .reverse_call_graph
            .get(&callee)
            .filter(|c| !c.is_empty())
        else {
            if ends.unknown {
                return true;
            }
            continue;
        };
        let mut callers: Vec<&FuncKey> = callers.iter().collect();
        callers.sort();
        for caller in callers {
            for (_, site) in sites.get(caller).into_iter().flatten() {
                // A call in a class statement the module body runs is the class's.
                let caller = cx.index.owner_at(caller, site.span);
                for bc in site
                    .project_callees()
                    .iter()
                    .filter(|bc| bc.callee == callee)
                {
                    // A path through an allowed caller runs inside it; judged lexically, the
                    // access stays the function's own, and the caller only tells the object's
                    // class.
                    if allowance.allows_callees(caller) {
                        allowed_on_paths.push(caller);
                        continue;
                    }
                    for k in (0..64).filter(|k| obj & (1u64 << k) != 0) {
                        // No origin (trailing empty origins are dropped, a parameter may be left
                        // to its default), or a value typed with a protocol whose implementations
                        // heki cannot list: an object of unknown class.
                        let origin = bc.params.get(k).filter(|o| !o.of_unlisted_protocol());
                        if let Some(o) = origin.filter(|o| o.typed_instance.is_some()) {
                            let written = ends.reported_at_caller.filter(|(member, _)| {
                                cx.index.summary(&callee).is_some_and(|s| {
                                    s.mutated_param_paths
                                        .get(&(k as u8))
                                        .is_some_and(|paths| paths.contains(*member))
                                })
                            });
                            let reported = |class: &str| {
                                written.is_some_and(|(member, reports)| reports(class, member))
                            };
                            if ends
                                .leave
                                .is_some_and(|l| o.instance_classes().any(|c| l(c) && !reported(c)))
                            {
                                return true;
                            }
                            continue;
                        }
                        match origin.and_then(|o| o.param.as_ref()) {
                            Some(&(p, None)) => {
                                let up = 1u64 << p;
                                if visited.insert((caller.clone(), up)) {
                                    queue.push_back((caller.clone(), up));
                                }
                            }
                            // Any other value is an object of unknown class too.
                            _ if ends.unknown => return true,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    allowed_on_paths.into_iter().for_each(|k| allowance.mark(k));
    false
}
