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

use super::call_owners::{CallOwnerRule, CallTargetPattern, calls_of};
use super::call_views::{CallViews, Made};
use super::{
    Accessed, Allowance, AllowedExamples, ClassMembers, ContractTarget, Entering, FamilyMembers,
    MemberNames, MemberPattern, Membership, MergedReports, Named, OwnerRule, ReadOwnerRule,
    placed_functions, project_classes, runs_inside_allowed, write_hits,
};
use crate::{CheckContext, SitesByCaller};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::{
    Access, ClassObjectOf, EntriesRead, FuncKey, NameEnds, Unresolved, UnresolvedWriteSite,
    WriteKind,
};
use heki_env::modes::{self, UNRESOLVED_OWNERS};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::path::Path;

/// What a contract does with the accesses heki cannot tie to a class (`unresolved`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnresolvedMode {
    /// `"ignore"`: none is reported.
    Ignore,
    /// `"report"`: each is reported.
    Report,
    /// `"unique"`, of an ownership contract: each is reported, but an access on an object of
    /// unknown class of a name a project class outside the targets' families has too
    /// ([`MemberNames`]), or of a target no project class has (a symbol outside the project, a
    /// name of a module), only where a path of callers binds the object to an instance of a
    /// target's class.
    Unique,
}

impl UnresolvedMode {
    /// The mode an ownership contract's `unresolved` value names, the first of
    /// [`UNRESOLVED_OWNERS`] when it leaves the key out ([`modes::value`]).
    pub(crate) fn named(value: Option<&str>) -> Self {
        match modes::value(value, UNRESOLVED_OWNERS) {
            "report" => Self::Report,
            "unique" => Self::Unique,
            _ => Self::Ignore,
        }
    }

    /// Whether the contract reports the accesses heki cannot tie to a class, its strict mode.
    pub(crate) fn is_strict(self) -> bool {
        self != Self::Ignore
    }
}

pub(super) fn mut205(cx: &CheckContext<'_>, rules: &[OwnerRule], out: &mut Vec<Diagnostic>) {
    let own = cx.config.write_owners.len();
    let strict = Strict::of(cx, ("write-owners", own), rules, |r| r.unresolved);
    if strict.is_empty() {
        return;
    }
    let views = CallViews::default();
    let mut classified: Classified<'_, (&Unresolved, NameText<'_>)> = Classified::default();
    // An attribute on an object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    // The classes of the targets of each rule a computed name on an object of unknown class may
    // write, by what heki knows of the name.
    let mut every_family: FxHashMap<(usize, NameText<'_>), FxHashSet<String>> =
        FxHashMap::default();
    // By the place of a target's contract in `rules` and its place there.
    let globs = std::cell::RefCell::new(GlobFamilies::default());
    let membership = |at: ((usize, usize), Made), t: &ContractTarget, member: &str| {
        let mut globs = globs.borrow_mut();
        let family = globs.of(cx, at, |m| {
            t.family_members(m, cx.decls, &t.keys_told_apart())
        });
        family.membership(member)
    };
    // Whether a write of an attribute name on an object of unknown class may be one of the
    // targets it hits ([`unique_to`]), by rule and name.
    let mut unique: FxHashMap<(usize, &str), bool> = FxHashMap::default();
    // Whether each target may hold a function, by the place [`GlobFamilies`] goes by.
    let mut functions: FxHashMap<(usize, usize), bool> = FxHashMap::default();
    // The targets of each rule that gain keys, and whether one gains a key its glob names.
    let gaining = |table: &Strict<'_, OwnerRule>| {
        let targets = table.all.targets.iter().enumerate();
        let gaining = targets.filter(|(_, t)| t.is_wildcard() && !t.classes.is_empty());
        gaining.map(|(k, _)| k).collect::<Vec<_>>()
    };
    let gaining: Vec<_> = strict.iter().map(gaining).collect();
    let mut gained: FxHashMap<(usize, usize, &str), bool> = FxHashMap::default();
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for w in &s.unresolved_write_sites {
            for (r, table) in strict.iter().enumerate() {
                let mut hits: Vec<usize> = (table.all.targets.iter().enumerate())
                    .filter(|(k, t)| {
                        let at = (table.contract, *k);
                        let function =
                            || *(functions.entry(at)).or_insert_with(|| t.may_hold_function(cx));
                        let of_calls = (at, table.all.allowance.made);
                        t.may_write_unresolved(w, |attr| membership(of_calls, t, attr), function)
                    })
                    .map(|(k, _)| k)
                    .collect();
                // A key that no class of a target may have: only `"report"` names the write, the
                // other modes pass it over.
                let reports_new = table.all.unresolved == UnresolvedMode::Report;
                let is_new = hits.is_empty();
                if let Some(key) = dict_key(w).filter(|_| is_new || reports_new) {
                    let gains = |k: &usize| {
                        let t = &table.all.targets[*k];
                        t.names_new(key)
                            && *(gained.entry((r, *k, key))).or_insert_with(|| t.gains(key))
                    };
                    hits.extend(gaining[r].iter().copied().filter(gains));
                    hits.sort_unstable();
                    hits.dedup();
                }
                if hits.is_empty() {
                    continue;
                }
                let name = match &w.what {
                    Unresolved::Receiver(attr) => Some(attr.as_str()),
                    _ => None,
                };
                let (rule, first) = table.judge(
                    cx,
                    (&mut *globs.borrow_mut(), name),
                    &mut hits,
                    |r| &r.targets,
                    |t, c, n| t.keeps(c, n),
                );
                let hits: Vec<_> = hits.iter().map(|k| &rule.targets[k - first]).collect();
                let owner = cx.index.owner_at(key, w.span);
                let access = Unseen {
                    func: owner,
                    obj: w.obj_params,
                };
                let text: NameText<'_> = (w.name_ends.as_deref(), w.names_function);
                // Asked for a write the rule judges only: it marks the protocol's entries.
                let allowed = || {
                    rule.allow_fresh && w.construction.is_new()
                        || name.is_some_and(|attr| {
                            let protocol = w.protocol.as_deref();
                            through_allowed_protocol(cx, &rule.allowance, protocol, attr)
                        })
                };
                let mut counts = |family: &FxHashSet<String>, callers: Callers<'_>| {
                    *(classified.entry((r, owner, w.obj_params, (&w.what, text)))).or_insert_with(
                        || access.counts(cx, &views, &rule.allowance, family, callers),
                    )
                };
                // Of a name a project class outside the targets' families has too, `MUT201`
                // reports a caller handing the write an instance of a target's class.
                if let Some(attr) = name {
                    let named = hits.iter().any(|t| t.names_project_members());
                    let is_unique = *unique.entry((r, attr)).or_insert_with(|| {
                        let in_family = |c: &str| hits.iter().any(|t| t.keeps(c, attr));
                        let globs = &mut globs.borrow_mut();
                        unique_to(rule.unresolved, globs, cx, (attr, named), in_family)
                    });
                    if !is_unique || is_new && !reports_new {
                        rule.allowance.marks.pass_over((cx, "MUT205", key), || {
                            named && !allowed() && counts(&no_class, Callers::TieEveryClass)
                        });
                        continue;
                    }
                }
                if allowed() {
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
                if !counts(family, callers) {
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
                    table.place,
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
        let own = strict.iter().flat_map(|s| (s.contract..).zip(s.each));
        let allowances = own.map(|(c, r)| (c, &r.allowance));
        for (key, path, s, placed) in placed_functions(cx, allowances, |_| true) {
            for w in s
                .typed_field_write_sites
                .own
                .iter()
                .filter(|w| w.via_chain.is_empty())
            {
                for &contract in &placed {
                    let rule = &rules[contract];
                    if rule.allow_fresh && w.construction.is_new() {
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

/// The constant key `w` writes in the `__dict__` of an object of unknown class.
pub(crate) fn dict_key(w: &UnresolvedWriteSite) -> Option<&str> {
    match &w.what {
        Unresolved::Receiver(attr) if w.kind == WriteKind::DictDirect => Some(attr),
        _ => None,
    }
}

/// A store in the `__dict__` of an object of unknown class ([`dict_key`]) adds what its class does
/// not declare, so a glob names its key though no class has the name. An assignment of such a name
/// (`obj.new = v`) is what any object gets ([`ContractTarget::matches_on_unknown`]).
impl ContractTarget {
    /// Whether the target names whole attributes by a glob.
    pub(super) fn is_wildcard(&self) -> bool {
        self.key.is_none() && self.attr.as_ref().is_some_and(MemberPattern::is_glob)
    }

    /// Whether the glob of the target names `key`, before its exclusions.
    pub(crate) fn names_new(&self, key: &str) -> bool {
        self.is_wildcard() && self.matches_attr(key)
    }

    /// Whether the target takes `key` as a member an object of its family gets. The classes that
    /// have the name are those the exclusions name with it, so one that does leaves none.
    pub(crate) fn gains(&self, key: &str) -> bool {
        let excluded = || self.exclude.iter().any(|entry| self.loses(entry, key));
        self.names_new(key) && !self.classes.is_empty() && !excluded()
    }

    /// Whether `entry`, one of the exclusions, names `key` as a member of a class of the family.
    pub(crate) fn loses(&self, entry: &ContractTarget, key: &str) -> bool {
        let names = |class: &String| entry.matches_entry(class, key, None);
        self.names_new(key) && entry.matches_attr(key) && self.classes.iter().any(names)
    }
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

/// The contract judging an access of an attribute name on an object of unknown class
/// ([`Strict::judge`]), its targets the access may be one of
/// ([`ContractTarget::matches_on_unknown`]), and whether an object of unknown class may be
/// one of them: one has the name ([`Membership::Has`]) rather than only an instance of its
/// classes holding it, and under `"unique"` no project class outside them has it too
/// ([`unique_to`]). Last, whether only such a class keeps a target of project classes from it.
type MatchedTargets<'r> = (&'r ReadOwnerRule<'r>, Vec<&'r ContractTarget>, [bool; 2]);

/// The contract judging a call of a method name on an object of unknown class
/// ([`Strict::judge`]), the places of its targets the call may be one of, the places of those
/// of them having the name ([`Membership::Has`]), whether an object of unknown class may be one of
/// these ([`unique_to`]), and whether one of these is a method of a project class.
type MatchedPatterns<'r> = (&'r CallOwnerRule<'r>, Vec<usize>, Vec<usize>, [bool; 2]);

/// Whether an access is a finding of a strict rule ([`Unseen::counts`]), by the rule, the
/// function, the parameters its object may be, and what is accessed (`N`: the name read or
/// called, the attribute or class written, which decides the targets it matches): the accesses
/// of one name in one function share it, and each would walk the same callers.
type Classified<'k, N> = FxHashMap<(usize, &'k FuncKey, u64, N), bool>;

/// The name of an attribute read on an object of unknown class, with the entries the read may
/// read: what decides the targets it may be one of.
type ReadName<'s> = (&'s str, &'s EntriesRead);

/// `MUT206`: reads of an attribute named like a target of a strict `read-owners` contract on
/// an object of unknown class.
pub(super) fn mut206(
    cx: &CheckContext<'_>,
    rules: &[ReadOwnerRule<'_>],
    out: &mut Vec<Diagnostic>,
) {
    let own = cx.config.read_owners.len();
    let strict = Strict::of(cx, ("read-owners", own), rules, |r| r.unresolved);
    if !cx.selection.is_enabled("MUT206") || strict.is_empty() {
        return;
    }
    let views = CallViews::default();
    // An object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    // The targets of each rule an attribute name matches, and the classes they cover, found once
    // per rule and name rather than once per read.
    let mut matched: FxHashMap<(usize, ReadName<'_>), MatchedTargets<'_>> = FxHashMap::default();
    let mut globs = GlobFamilies::default();
    // The place of each target in `globs` by the keys a read tells apart, which decide the
    // classes that have the member.
    let mut places: FxHashMap<(usize, usize, Vec<Option<&str>>), usize> = FxHashMap::default();
    let mut classified: Classified<'_, ReadName<'_>> = Classified::default();
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for a in &s.unresolved_access_sites {
            let Access::Read(kind) = a.access else {
                continue;
            };
            for (r, table) in strict.iter().enumerate() {
                // The classes of the targets an access of the name is one of through
                // ([`ContractTarget::keeps`]).
                let keeps = |t: &ContractTarget, c: &str| t.keeps_read(c, &a.name, &a.entries);
                let kept_by = |hits: &[&ContractTarget], c: &str| hits.iter().any(|t| keeps(t, c));
                let read: ReadName<'_> = (&a.name, &a.entries);
                let of_name = matched.entry((r, read));
                let &mut (rule, ref hits, [named, passed]) = of_name.or_insert_with(|| {
                    let mut named = false;
                    let mut hits: Vec<usize> = (table.all.targets.iter().enumerate())
                        .filter(|(_, t)| t.may_read_entries(&a.name, &a.entries))
                        .filter(|(k, t)| {
                            let membership = t.matches_on_unknown(&a.name, || {
                                let keys = t.keys_read(&a.entries);
                                let next = places.len();
                                let place = places.entry((r, *k, keys.clone())).or_insert(next);
                                let at = ((r, *place), table.all.allowance.made);
                                let family =
                                    globs.of(cx, at, |m| t.family_members(m, cx.decls, &keys));
                                family.membership(&a.name)
                            });
                            named |= membership == Membership::Has;
                            membership != Membership::Lacks
                        })
                        .map(|(k, _)| k)
                        .collect();
                    let of = (&mut globs, Some(&*a.name));
                    let (rule, first) =
                        table.judge(cx, of, &mut hits, |r| &r.targets, |t, c, n| t.keeps(c, n));
                    let hits: Vec<_> = hits.iter().map(|k| &rule.targets[k - first]).collect();
                    let classes = hits.iter().any(|t| t.names_project_members());
                    let unique = named
                        && unique_to(rule.unresolved, &mut globs, cx, (&a.name, classes), |c| {
                            kept_by(&hits, c)
                        });
                    (rule, hits, [unique, named && classes && !unique])
                });
                let reads_target = |class: &str| kept_by(hits, class);
                let owner = cx.index.owner_at(key, a.span);
                let access = Unseen {
                    func: owner,
                    obj: a.obj_params,
                };
                let counts = |named| {
                    let callers = Callers::of_targets(named, &reads_target);
                    access.counts(cx, &views, &rule.allowance, &no_class, callers)
                };
                // Asked for a read of a target only: it marks the protocol's entries.
                if hits.is_empty()
                    || through_allowed_protocol(cx, &rule.allowance, a.protocol.as_deref(), &a.name)
                    || !*classified
                        .entry((r, owner, a.obj_params, read))
                        .or_insert_with(|| {
                            let reported = counts(named);
                            if passed && !reported {
                                (rule.allowance.marks)
                                    .pass_over((cx, "MUT206", key), || counts(true));
                            }
                            reported
                        })
                {
                    continue;
                }
                let guarded = listed(hits.iter().map(|t| t.text.as_str()));
                let judged = rule.allowance.judged(cx.decls, owner);
                add(
                    cx,
                    &mut reports,
                    table.place,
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
        let own = strict.iter().flat_map(|s| (s.contract..).zip(s.each));
        let allowances = own.map(|(c, r)| (c, &r.allowance));
        for (key, path, s, placed) in placed_functions(cx, allowances, |_| true) {
            let own = s.typed_field_read_sites.iter();
            for read in own.filter(|r| r.counts_for_contracts()) {
                // The protocol test of the read, asked once ([`ContractTarget::matches_read`]).
                let through = std::cell::OnceCell::new();
                let asker = cx.decls.asker_of(key);
                for &contract in &placed {
                    let hits = |t: &ContractTarget| {
                        t.matches_read_through(cx.decls, asker, read, &through)
                    };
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
    let own = cx.config.call_owners.len();
    let strict = Strict::of(cx, ("call-owners", own), rules, |r| r.unresolved);
    if !cx.selection.is_enabled("MUT207") || strict.is_empty() {
        return;
    }
    let views = CallViews::default();
    let (sites, _) = views.calls(cx, Made::Anywhere);
    let references = cx.reference_sites_by_caller();
    // `MUT204` judges `type(h)._m()` by the declaration of the protocol typing `h`, as `h._m()`.
    let by_declaration = |rule: &CallOwnerRule<'_>, key: &FuncKey, span: Span| {
        let here = references.get(key).into_iter().flatten().map(|(_, s)| s);
        here.filter(|s| s.is_declared_call() && s.span == span)
            .any(|s| {
                let listed = (s.receiver_protocol())
                    .and_then(|p| cx.decls.protocol_implementers(p, cx.decls.asker_of(key)));
                listed.is_some() && !rule.targets.called(cx.decls, s).is_empty()
            })
    };
    // An object of unknown class is no class's own `self`.
    let no_class = FxHashSet::default();
    let mut classified: FxHashMap<(usize, &FuncKey, u64, &str), Vec<usize>> = FxHashMap::default();
    // The targets of each rule a method name matches, found once per rule and name.
    let mut matched: FxHashMap<(usize, &str), MatchedPatterns<'_>> = FxHashMap::default();
    let mut globs = GlobFamilies::default();
    let mut every_class: Option<Vec<String>> = None;
    let mut reports = MergedReports::default();
    for (key, s) in cx.defined_functions() {
        for a in s
            .unresolved_access_sites
            .iter()
            .filter(|a| a.access == Access::Call)
        {
            for (r, table) in strict.iter().enumerate() {
                let of_name = matched.entry((r, a.name.as_str()));
                let &mut (rule, ref hits, ref named, [unique, classes]) =
                    of_name.or_insert_with(|| {
                        let rule = table.all;
                        let mut matching = (Vec::new(), Vec::new());
                        for (i, p) in rule.targets.patterns.iter().enumerate() {
                            let membership = p.name.matches_on_unknown(&a.name, || {
                                // A text naming no class names members of any.
                                let family: Box<dyn Iterator<Item = &str>> = if p
                                    .name
                                    .names_any_class()
                                {
                                    let every = every_class.get_or_insert_with(|| {
                                        project_classes(cx).iter().map(|c| c.fqn.clone()).collect()
                                    });
                                    Box::new(every.iter().map(String::as_str))
                                } else {
                                    Box::new(p.family().iter().map(String::as_str))
                                };
                                let at = ((r, i), table.all.allowance.made);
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
                        let name = (&*a.name, classes);
                        let unique = matching.1.is_empty()
                            || unique_to(rule.unresolved, &mut globs, cx, name, in_family);
                        let of = (&mut globs, Some(&*a.name));
                        let takes =
                            |p: &CallTargetPattern, c: &str, _: &str| p.family().contains(c);
                        let (rule, first) =
                            table.judge(cx, of, &mut matching.0, |r| &r.targets.patterns, takes);
                        matching.1.retain(|i| matching.0.contains(i));
                        let places = matching.0.iter_mut().chain(&mut matching.1);
                        places.for_each(|i| *i -= first);
                        (rule, matching.0, matching.1, [unique, classes])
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
                            let allowance = rule.allowance_for(group);
                            let counts = |named| {
                                let callers = Callers::of_targets(named, &calls_target);
                                access.counts(cx, &views, &allowance, &no_class, callers)
                            };
                            if counts(named && unique) {
                                counted.extend_from_slice(group);
                            } else if named && classes && !unique {
                                (allowance.marks).pass_over((cx, "MUT207", key), || counts(true));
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
                    table.place,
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
        let own = strict.iter().flat_map(|s| (s.contract..).zip(s.each));
        let allowances = own.map(|(c, r)| (c, &r.allowance));
        for (key, path, _, placed) in placed_functions(cx, allowances, |_| true) {
            for &(_, site) in calls_of(sites, &references, key) {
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
    /// Those that code outside the test modules writes, for a contract judged by its calls.
    of_program: Option<ClassMembers<'a>>,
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
        (target, made): ((usize, usize), Made),
        family: impl FnOnce(&ClassMembers<'a>) -> FamilyMembers<'a>,
    ) -> &FamilyMembers<'a> {
        let members = match made {
            Made::Anywhere => &mut self.members,
            Made::ByProgram => &mut self.of_program,
        };
        let members = members
            .get_or_insert_with(|| ClassMembers::new(cx.index, |code| made.are_by(cx, code)));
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
            .get_or_insert_with(|| ClassMembers::new(cx.index, |_| true));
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

/// A strict contract, or under `"unique"` those of a table with names: a name that the targets of
/// two of them have is not one of two owners, so all of them judge its accesses together.
struct Strict<'r, R> {
    /// The place of the first in the configuration.
    contract: usize,
    /// That of the reports ([`Diagnostic::contracts`]): an object of unknown class is of no value.
    place: usize,
    each: &'r [R],
    /// The contract over all of them, whose targets are theirs one after another.
    all: &'r R,
    /// The targets of `all` with a class that has a member name, by name.
    having: std::cell::RefCell<FxHashMap<String, FxHashSet<usize>>>,
}

impl<'r, R> Strict<'r, R> {
    /// The strict contracts of `rules`, by their mode `unresolved`: the `own` ones of the
    /// configuration, and after them those over the values of a table (`HekiConfig::with_joined`).
    fn of(
        cx: &CheckContext<'_>,
        (kind, own): (&str, usize),
        rules: &'r [R],
        unresolved: impl Fn(&R) -> UnresolvedMode,
    ) -> Vec<Self> {
        let mut joined = rules[own..].iter();
        let mut out = Vec::new();
        for (contract, rule) in rules[..own].iter().enumerate() {
            let table = cx.config.sources.of_one_table(kind, contract);
            let several = table.len() > 1;
            let over = (several && contract == table.start)
                .then(|| joined.next())
                .flatten();
            let (each, all) = match unresolved(rule) {
                UnresolvedMode::Ignore => continue,
                UnresolvedMode::Unique if several => (&rules[table], over),
                _ => (std::slice::from_ref(rule), Some(rule)),
            };
            out.extend(all.map(|all| Self {
                contract,
                place: cx.config.sources.whole(kind, contract),
                each,
                all,
                having: Default::default(),
            }));
        }
        out
    }

    /// Who judges an access that may be of the targets `hits` of [`Self::all`]: the contract of a
    /// value when they are all of that one, so that another value's code is outside it. With the
    /// place of its first target in `all`.
    ///
    /// A written-out name matches for every value. Where some of the targets have a class
    /// (`takes`) with the member accessed, the access is of those alone, and `hits` keeps them.
    fn judge<'a, T>(
        &self,
        cx: &CheckContext<'a>,
        (globs, name): (&mut GlobFamilies<'a>, Option<&str>),
        hits: &mut Vec<usize>,
        targets: impl Fn(&R) -> &Vec<T>,
        takes: impl Fn(&T, &str, &str) -> bool,
    ) -> (&'r R, usize) {
        if let Some(name) = name.filter(|_| self.each.len() > 1) {
            let mut having = self.having.borrow_mut();
            let having = having.entry(name.to_owned()).or_insert_with(|| {
                let mut has = |t| !globs.only_family_has(cx, (name, true), |c| !takes(t, c, name));
                let all = targets(self.all).iter().enumerate();
                all.filter_map(|(k, t)| has(t).then_some(k)).collect()
            });
            if hits.iter().any(|k| having.contains(k)) {
                hits.retain(|k| having.contains(k));
            }
        }
        let mut first = 0;
        for rule in self.each {
            let own = first..first + targets(rule).len();
            if hits.iter().all(|k| own.contains(k)) {
                return (rule, first);
            }
            first = own.end;
        }
        (self.all, 0)
    }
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
    fn counts<'a>(
        &self,
        cx: &CheckContext<'a>,
        views: &CallViews<'a>,
        allowance: &Allowance,
        family: &FxHashSet<String>,
        callers: Callers<'_>,
    ) -> bool {
        let (sites, _) = views.calls(cx, allowance.made);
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
        let callers = allowance.made.callers_of(cx, &callee);
        if callers.is_empty() && ends.unknown {
            return true;
        }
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
