//! The strict modes of the ownership contracts (`unresolved = "report"`): `MUT205`
//! (`unresolved-guarded-write`, `write-owners`), `MUT206` (`unresolved-guarded-read`,
//! `read-owners`), and `MUT207` (`unresolved-guarded-call`, `call-owners`). `MUT201`, `MUT203`,
//! and `MUT204` report the accesses they can tie to a target class; these rules count the ones
//! they cannot: an attribute or method named like a target, accessed on an object of unknown
//! class (a parameter no caller types, a loop variable, an untyped call result, `Any`, a
//! protocol whose implementations heki cannot list), and an attribute name computed at run time
//! written on a target class, an instance of one, or an object of unknown class. Each is one
//! finding at the access, so a baseline
//! ratchets them down as annotations and refactorings make the accesses visible to the typed
//! rules.

use super::call_owners::{CallOwnerRule, calls_of};
use super::{
    Accessed, Allowance, AllowedExamples, ClassMembers, ContractTarget, Entering, FamilyMembers,
    MemberNames, Membership, MergedReports, Named, OwnerRule, ReadOwnerRule, UnresolvedMode,
    placed_functions, project_classes, runs_inside_allowed, write_hits,
};
use crate::{CheckContext, SitesByCaller};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::{Access, Asker, ClassObjectOf, Construction, FuncKey, NameEnds, Unresolved};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::path::Path;

pub(super) fn mut205(cx: &CheckContext<'_>, rules: &[OwnerRule], out: &mut Vec<Diagnostic>) {
    let strict = strict_rules(rules, |r| r.unresolved.is_strict());
    if strict.is_empty() {
        return;
    }
    let sites = cx.sites_by_caller();
    let mut classified: Classified<'_, (&Unresolved, NameText<'_>)> = Classified::default();
    // An attribute on an object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    // The classes of the targets of each rule a computed name on an object of unknown class may
    // write, by what heki knows of the name.
    let mut every_family: FxHashMap<(usize, NameText<'_>), FxHashSet<String>> =
        FxHashMap::default();
    // By the place of a target's contract in `rules` and its place there.
    let globs = std::cell::RefCell::new(GlobFamilies::default());
    let membership = |at: (usize, usize), t: &ContractTarget, member: &str| {
        let mut globs = globs.borrow_mut();
        let family = globs.of(cx, at, |members| t.family_members(members, cx.decls));
        family.membership(member)
    };
    // Whether a write of an attribute name on an object of unknown class may be one of the
    // targets it hits ([`unique_to`]), by rule and name.
    let mut unique: FxHashMap<(usize, &str), bool> = FxHashMap::default();
    // Whether each target may hold a function, by the place [`GlobFamilies`] goes by.
    let mut functions: FxHashMap<(usize, usize), bool> = FxHashMap::default();
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for w in &s.unresolved_write_sites {
            for (r, &(contract, rule)) in strict.iter().enumerate() {
                let hits: Vec<_> = (rule.targets.iter().enumerate())
                    .filter(|(k, t)| {
                        let at = (contract, *k);
                        let function =
                            || *(functions.entry(at)).or_insert_with(|| t.may_hold_function(cx));
                        t.may_write_unresolved(w, |attr| membership(at, t, attr), function)
                    })
                    .map(|(_, t)| t)
                    .collect();
                // Of a name a project class outside the targets' families has too, `MUT201`
                // reports a caller handing the write an instance of a target's class.
                if let Unresolved::Receiver(attr) = &w.what
                    && !hits.is_empty()
                    && !*unique.entry((r, attr.as_str())).or_insert_with(|| {
                        let in_family = |c: &str| hits.iter().any(|t| t.keeps(c, attr));
                        let named = hits.iter().any(|t| t.names_project_members());
                        unique_to(
                            rule.unresolved,
                            &mut globs.borrow_mut(),
                            cx,
                            (attr, named),
                            in_family,
                        )
                    })
                {
                    continue;
                }
                if hits.is_empty() || rule.allow_fresh && w.construction == Construction::Yes {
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
                // leaves the write to this rule.
                let name_family = &mut FxHashSet::default();
                let text: NameText<'_> = (w.name_ends.as_deref(), w.names_function);
                let (family, callers): (&FxHashSet<String>, _) = match &w.what {
                    Unresolved::Name(_) | Unresolved::Existing(_) => {
                        *name_family = families(&hits);
                        (name_family, Callers::Ignored)
                    }
                    Unresolved::Receiver(_) | Unresolved::Items(_) => {
                        (&no_class, Callers::TieEveryClass)
                    }
                    // The module is named, no caller binds it.
                    Unresolved::Module(_) => (&no_class, Callers::Ignored),
                    // No caller decides a name of a module: the write names it, or none.
                    Unresolved::AnyModule(_) => (&no_class, Callers::Ignored),
                    Unresolved::Anything => (
                        every_family
                            .entry((r, text))
                            .or_insert_with(|| families(&hits)),
                        Callers::LeaveTargetClasses(&writes_target),
                    ),
                };
                let owner = cx.index.owner_at(key, w.span);
                let access = Unseen {
                    func: owner,
                    obj: w.obj_params,
                };
                let counts = *classified
                    .entry((r, owner, w.obj_params, (&w.what, text)))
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
                let guarded = listed(hits.iter().map(|t| t.text.as_str()));
                let what = match &w.what {
                    Unresolved::Receiver(attr) => format!(
                        "writes `{attr}` ({}) on an object of unknown class",
                        w.kind.describe()
                    ),
                    Unresolved::Name(_) | Unresolved::Existing(_) => format!(
                        "writes an attribute named at run time ({}) on `{target}`",
                        w.kind.describe()
                    ),
                    Unresolved::Anything => {
                        let object = match &w.class_object {
                            None => "an object of unknown class".to_owned(),
                            Some(ClassObjectOf::Unnamed) => {
                                "a class object of unknown class".to_owned()
                            }
                            Some(ClassObjectOf::Class(class)) => format!(
                                "the class object `{}`",
                                cx.decls.class_qualname(class).unwrap_or(class)
                            ),
                        };
                        format!(
                            "writes an attribute named at run time ({}) on {object}",
                            w.kind.describe()
                        )
                    }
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
                .own
                .iter()
                .filter(|w| w.via_chain.is_empty())
            {
                for &contract in &placed {
                    let rule = &rules[contract];
                    if rule.allow_fresh && w.construction == Construction::Yes {
                        continue;
                    }
                    // Named as the attribution charges the write.
                    let (charged, hits) = write_hits(cx, key, &rule.targets, w);
                    if !hits.is_empty() {
                        add_example(examples, contract, &charged.attr, (key, path));
                    }
                }
            }
        }
    });
}

/// What heki knows of a computed name (`UnresolvedWriteSite::name_ends`, `names_function`), which
/// with the rule decides the targets it may write.
type NameText<'s> = (Option<&'s NameEnds>, bool);

/// The classes `targets` cover: their class families together.
fn families(targets: &[&ContractTarget]) -> FxHashSet<String> {
    targets
        .iter()
        .flat_map(|t| t.classes.iter().cloned())
        .collect()
}

/// The targets of a rule an access of an attribute name on an object of unknown class may be
/// one of ([`ContractTarget::matches_on_unknown`]), and whether an object of unknown class may be
/// one of them: one has the name ([`Membership::Has`]) rather than only an instance of its
/// classes holding it, and under `"unique"` no project class outside them has it too
/// ([`unique_to`]).
type MatchedTargets<'r> = (Vec<&'r ContractTarget>, bool);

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
                // The classes of the targets an access of the name is one of through
                // ([`ContractTarget::keeps`]).
                let kept_by =
                    |hits: &[&ContractTarget], c: &str| hits.iter().any(|t| t.keeps(c, &a.name));
                let (hits, named) = matched.entry((r, a.name.as_str())).or_insert_with(|| {
                    let mut named = false;
                    let hits: Vec<&ContractTarget> = (rule.targets.iter().enumerate())
                        .filter(|(k, t)| {
                            let membership = t.matches_on_unknown(&a.name, || {
                                let at = (r, *k);
                                let family = globs.of(cx, at, |m| t.family_members(m, cx.decls));
                                family.membership(&a.name)
                            });
                            named |= membership == Membership::Has;
                            membership != Membership::Lacks
                        })
                        .map(|(_, t)| t)
                        .collect();
                    let classes = hits.iter().any(|t| t.names_project_members());
                    let named = named
                        && unique_to(rule.unresolved, &mut globs, cx, (&a.name, classes), |c| {
                            kept_by(&hits, c)
                        });
                    (hits, named)
                });
                let reads_target = |class: &str| kept_by(hits, class);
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
    let references = cx.reference_sites_by_caller();
    // `MUT204` judges `type(h)._m()` by the declaration of the protocol typing `h`, as `h._m()`.
    let by_declaration = |rule: &CallOwnerRule<'_>, key: &FuncKey, span: Span| {
        let here = references.get(key).into_iter().flatten().map(|(_, s)| s);
        here.filter(|s| s.is_declared_call() && s.span == span)
            .any(|s| {
                let listed = (s.receiver_protocol())
                    .and_then(|p| cx.decls.protocol_implementers(p, Asker::Tests));
                listed.is_some() && !rule.targets.called(cx.decls, s).is_empty()
            })
    };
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
                    for (i, p) in rule.targets.patterns.iter().enumerate() {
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
                            let at = (r, i);
                            let family = globs.of(cx, at, |m| m.of_family(cx.decls, family));
                            family.membership(&a.name)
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
                    let classes = (matching.1.iter())
                        .any(|&i| rule.targets.patterns[i].names_project_methods());
                    if !matching.1.is_empty()
                        && !unique_to(
                            rule.unresolved,
                            &mut globs,
                            cx,
                            (&a.name, classes),
                            in_family,
                        )
                    {
                        matching.1.clear();
                    }
                    matching
                });
                // Asked for a call of a target only: it marks the protocol's entries.
                if hits.is_empty()
                    || through_allowed_protocol(cx, &rule.allowance, a.protocol.as_deref(), &a.name)
                    || (rule.allowance).allows_decorator_call(cx, key, a.span)
                    || by_declaration(rule, key, a.span)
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
            for &(_, site) in calls_of(&sites, &references, key) {
                for &contract in &placed {
                    let rule = &rules[contract];
                    let called = rule.targets.called(cx.decls, site).into_iter().flatten();
                    for callee in called.flat_map(|i| rule.targets.called_at(cx.decls, i, site)) {
                        let method = callee.rsplit('.').next().unwrap_or(&callee);
                        add_example(examples, contract, method, (key, path));
                    }
                }
            }
        }
    });
}

/// The member names of the class families of the targets of strict rules that a match on an
/// object of unknown class asks: a glob's, or those a target with `exclude` entries names
/// ([`ContractTarget::family_members`]). Found the first time an access needs a target's, by
/// target (the rule and the target's place in it).
#[derive(Default)]
pub(crate) struct GlobFamilies<'a> {
    members: Option<ClassMembers<'a>>,
    families: FxHashMap<(usize, usize), FamilyMembers<'a>>,
    /// The classes having each member name, found the first time a rule with
    /// `unresolved = "unique"` asks ([`Self::only_family_has`]).
    names: Option<MemberNames<'a>>,
}

impl<'a> GlobFamilies<'a> {
    /// The member names of the target's class family, `family` finding them the first time.
    pub(crate) fn of(
        &mut self,
        cx: &CheckContext<'a>,
        target: (usize, usize),
        family: impl FnOnce(&ClassMembers<'a>) -> FamilyMembers<'a>,
    ) -> &FamilyMembers<'a> {
        let members = self
            .members
            .get_or_insert_with(|| ClassMembers::new(cx.index));
        self.families
            .entry(target)
            .or_insert_with(|| family(members))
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
        let names = (self.names)
            .get_or_insert_with(|| MemberNames::new(cx.index, (cx.decls, cx.kb), members));
        names.only_family_has(name, named, in_family)
    }
}

/// Whether an access of `name` on an object of unknown class may be one of the targets whose
/// families `in_family` takes, under a rule's `unresolved` mode: under `"unique"`, only when no
/// project class outside them has the name too, and unless a target names it as a member of its
/// project classes (`named`), only when one of their classes has it: a name no project class
/// has, of a target outside the project or of a module, may be any other library's. Else the
/// object may be an instance of another class, or of no project class at all, and only a path
/// of callers binding it to an instance of a target's class makes the access one of a target.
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
        (target.to_owned(), name, Accessed::alone(target)),
        (key.fqn(), span),
        note,
        message,
        Vec::new,
        &Entering::default(),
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
    /// allowed: allowed functions, `forbidden-*`, a class's own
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
        let (leave, unknown) = match callers {
            Callers::Ignored => return true,
            Callers::TieEveryClass => (None, true),
            Callers::LeaveTargetClasses(accepts) => (Some(accepts), true),
            Callers::BindTargetClasses(accepts) => (Some(accepts), false),
        };
        if self.obj == 0 {
            return unknown;
        }
        let ends = Ends { leave, unknown };
        unknown_above(cx, sites, allowance, self.func, self.obj, ends)
    }
}

/// What ends a path of callers in a finding ([`unknown_above`]).
struct Ends<'f> {
    /// An instance of a class this accepts.
    leave: Option<&'f dyn Fn(&str) -> bool>,
    /// An object of unknown class.
    unknown: bool,
}

/// Whether the object of `func`'s parameters `obj` comes, on some path of project callers
/// (outside the contract's allowed functions, unless it judges lexically), from an object heki
/// cannot rule out (`ends`): one of unknown class (a caller passes one that is not its own
/// parameter, typed with a protocol whose implementations heki cannot list, or with a class
/// outside the project an object of any class may be an instance of, `Any` or a protocol; or the
/// path ends in a function without project callers), or an instance of a class `ends.leave`
/// accepts. Arguments of other classes end a path: of other project classes, and of a class
/// outside the project the caller types them with (`sqlite3.connect(...)`, [`outside_class`])
/// unless `ends.leave` accepts it or a project class an instance of it may be
/// ([`heki_effect::ProjectDecls::outside_instances`]), which without `ends.leave` leaves the
/// object of unknown class.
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
    // Whether a project class an argument of each class outside the project may be an instance
    // of ([`heki_effect::ProjectDecls::outside_instances`]) ends a path (`None`: an object of
    // too many classes or any class may be one), once per class however many callers pass one.
    let mut outside: FxHashMap<&str, Option<bool>> = FxHashMap::default();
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
                            if ends
                                .leave
                                .is_some_and(|l| o.instance_classes().any(|c| l(c)))
                            {
                                return true;
                            }
                            continue;
                        }
                        if let Some((class, exact)) = origin.and_then(|o| outside_class(cx, o))
                            && let Some(derived) = *outside.entry(class).or_insert_with(|| {
                                let classes = cx.decls.outside_instances(class, cx.kb)?;
                                Some(classes.iter().any(|c| ends.leave.is_none_or(|l| l(c))))
                            })
                        {
                            // A project class an instance of it may be may be a target's
                            // (`derived`): `leave` judges it, and without one (a write, which
                            // `MUT201` ties at the caller to the class heki knows) the object
                            // stays of unknown class.
                            if ends.leave.is_some_and(|l| l(class)) || (derived && !exact) {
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

/// The class outside the project the caller types an argument `o` with
/// ([`heki_effect::ArgOrigin::class`]: `sqlite3.connect(...)`, `parser.parse_args()`), with
/// whether the argument is an instance of exactly that class, which the caller constructs by
/// naming it ([`heki_effect::ArgOrigin::exact`]). `None` for an argument of no such class.
fn outside_class<'o>(
    cx: &CheckContext<'_>,
    o: &'o heki_effect::ArgOrigin,
) -> Option<(&'o str, bool)> {
    let class = o.class.as_deref()?.class();
    (!cx.decls.is_project_class(class)).then_some((class, o.exact))
}
