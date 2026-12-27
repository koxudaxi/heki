//! The value a `cached_property` keeps, judged by the wildcard targets of a `write-owners`
//! contract (`MUT201`): the first read of the property stores what its getter returns in the
//! `__dict__` of the instance, under the property's name.

use super::{JudgeState, OwnerRule};
use crate::mut_rules::{
    Accessed, ContractTarget, FirstCallers, MemberPattern, Named, WriteSiteView, matched_name,
    member_text, outside_allowed,
};
use crate::{CheckContext, message_then_help};
use heki_ast::Place;
use heki_effect::{FuncKey, NewArg, TypedFieldWriteSite, WriteKind, is_stub};
use heki_semantic::mangling;

/// Whether a target of `rule` counts the values cached properties keep. A name written out is
/// the state the contract is about, whose getter fills it: the contract watches who drops or
/// replaces it. No caller of a property holds a lock for it (`guarded-by`).
fn counts_kept_values(rule: &OwnerRule) -> bool {
    rule.allowance.guarded_by().is_none() && rule.targets.iter().any(names_by_wildcard)
}

fn names_by_wildcard(target: &ContractTarget) -> bool {
    target.attr.as_ref().is_some_and(MemberPattern::is_glob)
}

/// The store each `cached_property` of the project makes, by its getter.
pub(super) fn kept_values<'c>(
    cx: &CheckContext<'c>,
    rules: &[OwnerRule],
) -> Vec<(&'c FuncKey, TypedFieldWriteSite)> {
    if !rules.iter().any(counts_kept_values) {
        return Vec::new();
    }
    (cx.defined_functions().into_iter())
        .filter_map(|(key, getter)| {
            let span = getter.kept.as_ref()?.stored_value?;
            let path = cx.index.file_of(key).filter(|path| !is_stub(path))?;
            let class = getter.owner_class_qualname.as_deref()?;
            let store = TypedFieldWriteSite {
                class_qualname: cx.decls.canonical(&format!("{}.{class}", key.module)),
                attr: mangling::member_name(&key.qualname).into_owned(),
                kind: WriteKind::DictDirect,
                place: Place::new(path, span),
                via_chain: Default::default(),
                obj_params: 1,
                fresh: false,
                key: None,
                construction: NewArg::Old,
                contexts: 0,
                through_protocol: false,
                key_from: Default::default(),
                passed: false,
                indirect: None,
                accessor: None,
            };
            Some((key, store))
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
        (getter, store): (&'c FuncKey, &'c TypedFieldWriteSite),
    ) {
        let view = WriteSiteView::of_own(store);
        let member = member_text(view.class_qualname, view.attr, None);
        let reach = Accessed::of_class(&member, view.class_qualname);
        // Reading the property stores the coroutine or the generator, whose body runs later.
        let runs_later = (cx.index.summary(getter)).is_some_and(|s| s.is_async || s.is_generator);
        let first = match runs_later {
            true => FirstCallers::Reads,
            false => FirstCallers::All,
        };
        for (r, rule) in rules.iter().enumerate() {
            if !counts_kept_values(rule) {
                continue;
            }
            let allowance = &rule.allowance;
            for (_, (k, t, _)) in rule.written(cx, getter, view) {
                if !names_by_wildcard(t) {
                    continue;
                }
                allowance.marks.judge((cx, "MUT201", getter), || false);
                if allowance.allows(getter)
                    || !allowance.in_scope(getter)
                    || allowance.owns(cx, getter, &t.classes, (view.obj, view.obj))
                {
                    continue;
                }
                let (sites, _) = self.views.calls(cx, allowance.made);
                let (judged, obj) = allowance.judged_access(cx.decls, getter, view.obj);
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
                    let place =
                        allowance.where_text("write owners", "forbidden writers", &rule.label);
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
}
