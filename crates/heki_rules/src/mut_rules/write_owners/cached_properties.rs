//! The value a `cached_property` keeps, judged by the wildcard targets of a `write-owners`
//! contract (`MUT201`): the first read of the property stores what its getter returns in the
//! `__dict__` of the instance, under the property's name.

use super::{JudgeState, OwnerRule};
use crate::mut_rules::{Accessed, FirstCallers, Named, matched_name, member_text, outside_allowed};
use crate::{CheckContext, message_then_help};
use heki_ast::Place;
use heki_effect::{FuncKey, is_stub};
use heki_semantic::mangling;
use rustc_hash::FxHashMap;

/// The store a `cached_property` makes in an instance of `class` and the targets that name it, by
/// the place of their contract and their place there.
pub(super) struct KeptValue<'c> {
    getter: &'c FuncKey,
    place: Place,
    class: String,
    member: String,
    hits: Vec<(usize, usize)>,
}

/// The targets that count the values cached properties keep, by the classes they cover. A name
/// written out is the state the contract is about, whose getter fills it: the contract watches
/// who drops or replaces it. No caller of a property holds a lock for it (`guarded-by`).
fn counting(rules: &[OwnerRule]) -> FxHashMap<&str, Vec<(usize, usize)>> {
    let mut by_class: FxHashMap<&str, Vec<(usize, usize)>> = FxHashMap::default();
    let rules = (rules.iter().enumerate()).filter(|(_, r)| r.allowance.guarded_by().is_none());
    for (r, rule) in rules {
        for (k, t) in (rule.targets.iter().enumerate()).filter(|(_, t)| t.is_wildcard()) {
            for class in &t.classes {
                by_class.entry(class).or_default().push((r, k));
            }
        }
    }
    by_class
}

/// The stores of the `cached_property` getters of the project that a target of `rules` names.
pub(super) fn kept_values<'c>(cx: &CheckContext<'c>, rules: &[OwnerRule]) -> Vec<KeptValue<'c>> {
    let counting = counting(rules);
    if counting.is_empty() {
        return Vec::new();
    }
    (cx.defined_functions().into_iter())
        .filter_map(|(key, getter)| {
            let span = getter.kept.as_ref()?.stored_value?;
            let path = cx.index.file_of(key).filter(|path| !is_stub(path))?;
            let class = getter.owner_class_qualname.as_deref()?;
            let class = cx.decls.canonical(&format!("{}.{class}", key.module));
            let attr = mangling::member_name(&key.qualname);
            let named = counting.get(class.as_str())?.iter().copied();
            let hits: Vec<_> = named
                .filter(|&(r, k)| rules[r].targets[k].matches_entry(&class, &attr, None))
                .collect();
            (!hits.is_empty()).then(|| KeptValue {
                getter: key,
                place: Place::new(path, span),
                member: member_text(&class, &attr, None),
                class,
                hits,
            })
        })
        .collect()
}

impl<'c> JudgeState<'c> {
    /// Judge the store of a `cached_property` in its getter: whichever code reads the property
    /// first runs the store, and none of it decides that the property keeps its value.
    pub(super) fn judge_kept_value(
        &mut self,
        cx: &CheckContext<'c>,
        rules: &[OwnerRule],
        store: &'c KeptValue<'c>,
    ) {
        let (getter, member) = (store.getter, &store.member);
        let reach = Accessed::of_class(member, &store.class);
        let first = match cx.index.summary(getter) {
            // Reading the property stores the coroutine, whose body runs later.
            Some(s) if s.is_async => FirstCallers::Reads,
            _ => FirstCallers::All,
        };
        let first_param: u64 = 1;
        for &(r, k) in &store.hits {
            let rule = &rules[r];
            let (allowance, t) = (&rule.allowance, &rule.targets[k]);
            allowance.marks.judge((cx, "MUT201", getter), || false);
            if allowance.allows(getter)
                || !allowance.in_scope(getter)
                || allowance.owns(cx, getter, &t.classes, (first_param, first_param))
            {
                continue;
            }
            let (sites, _) = self.views.calls(cx, allowance.made);
            let (judged, obj) = allowance.judged_access(cx.decls, getter, first_param);
            let Some(entering) =
                outside_allowed(cx, sites, allowance, &t.classes, &judged, obj, first)
            else {
                continue;
            };
            let named = format!("`{}`", matched_name(&t.text, || member.clone()));
            let name = Named {
                target: &t.text,
                named: &named,
                rank: k,
                contract: r,
            };
            let mut way_out = "leave the property out of the target with `exclude`".to_owned();
            if !allowance.has_forbidden() {
                let name = getter.fqn();
                way_out.push_str(&format!(", or name `{name}` in `allowed-writers`"));
            }
            let help = message_then_help(rule.note.as_deref(), Some(way_out));
            let message = || {
                let place = allowance.where_text("write owners", "forbidden writers", &rule.label);
                format!(
                    "`{}` writes {named} (the value its `cached_property` keeps) {place}",
                    getter.qualname
                )
            };
            self.reports.add(
                &store.place.path,
                getter,
                store.place.span,
                (r, name, reach),
                (getter.fqn(), store.place.span),
                help.as_deref(),
                message,
                Vec::new,
                &entering,
            );
        }
    }
}
