//! What a boundary's `forbid-writes` sees of a property's setter and deleter: the function that
//! assigns or deletes the property makes the writes of the accessor it runs.

use super::{Boundary, Reach};
use crate::CheckContext;
use crate::mut_rules::{WriteSiteView, accessor_run};
use heki_effect::TypedFieldWriteSite;
use std::borrow::Cow;

/// A typed write, and the places in `forbid-writes` a setter making it answers for in its body.
pub(super) type JudgedWrite<'w> = (&'w TypedFieldWriteSite, &'w [usize]);

impl<'a> Reach<'a> {
    /// The typed writes node `i` makes itself, then the forbidden ones of the accessors they run:
    /// none where an entry forbids the assignment itself, or `allow-calls` names the accessor.
    pub(super) fn typed_writes<'r>(
        &self,
        cx: &'r CheckContext<'_>,
        b: &Boundary,
        i: usize,
    ) -> Vec<(Cow<'r, TypedFieldWriteSite>, Vec<usize>)>
    where
        'a: 'r,
    {
        let function = &self.nodes[i].0;
        let summary = cx.index.summary(function).into_iter();
        let all = summary.flat_map(|s| &s.typed_field_write_sites.own);
        let own = Vec::from_iter(self.facts(i, |m| &m.field_writes, all, |w| w.place.span));
        let mut writes = Vec::from_iter(own.iter().map(|w| (Cow::Borrowed(*w), Vec::new())));
        let accessor_of = |w| accessor_run(cx.decls, function, &WriteSiteView::of_own(w));
        let forbidden = |w: JudgedWrite<'_>| !self.write_buckets(cx, b, i, w, &[]).is_empty();
        for w in own {
            let new = b.allow_fresh && w.construction.is_new();
            let Some(run) = accessor_of(w).filter(|_| new || !forbidden((w, &[]))) else {
                continue;
            };
            let run_on = (w.class_qualname.as_str(), &run);
            let made = b
                .accessor_writes
                .of(cx, run_on, &b.forbid_writes, |_| b.in_scope(&run.0));
            let made = made.iter().map(|(of, answered)| {
                let made = TypedFieldWriteSite {
                    attr: of.attr.clone(),
                    kind: of.kind,
                    key: of.key.clone(),
                    key_from: of.key_from,
                    construction: w.construction.clone().of_write(of.kind),
                    ..w.clone()
                };
                (Cow::Owned(made), answered.clone())
            });
            let made = Vec::from_iter(made.filter(|(w, answered)| forbidden((w, answered))));
            match b.allows_callee(&run.0) {
                true if made.is_empty() => {}
                true => b.mark_callee(&run.0),
                false => writes.extend(made),
            }
        }
        writes
    }
}
