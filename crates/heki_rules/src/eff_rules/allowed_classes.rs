//! What a call of a class that `allow-calls` names runs without the code writing it, like the
//! default factories of its fields. It is recorded at the place of the call, and is allowed with
//! it.

use super::Boundary;
use crate::CheckContext;
use heki_ast::Span;
use heki_effect::{CallSite, ExternalAccess};
use rustc_hash::FxHashMap;
use std::path::Path;

/// The calls of one function that build an instance of a class `allow-calls` names, by place.
#[derive(Default)]
pub(super) struct AllowedClasses<'a>(FxHashMap<Span, (&'a CallSite, &'a str)>);

impl<'a> AllowedClasses<'a> {
    /// Those of `sites`, where the call the code writes at a place is the last one there.
    pub(super) fn of(
        cx: &CheckContext<'_>,
        b: &Boundary,
        sites: &[(&'a Path, &'a CallSite)],
    ) -> Self {
        if b.allowances.allow_calls.is_empty() {
            return Self::default();
        }
        let built = sites.iter().map(|(_, site)| *site);
        let built = built.filter_map(|site| Some((site.span, (site, site.constructs.as_deref()?))));
        let mut built: FxHashMap<_, _> = built.collect();
        built.retain(|_, (site, _)| b.allows_call(cx, site));
        Self(built)
    }

    /// Whether one of them runs `site`, a call of something no entry names.
    pub(super) fn run(&self, cx: &CheckContext<'_>, b: &Boundary, site: &CallSite) -> bool {
        let Some((written, class)) = self.0.get(&site.span) else {
            return false;
        };
        let run = !std::ptr::eq(*written, site) && !b.allows_call(cx, site);
        if run {
            Self::mark(cx, b, class);
        }
        run
    }

    /// Whether an entry allows the library call `access`: it names the function, or one of them
    /// makes the call.
    pub(super) fn allows_access(
        &self,
        cx: &CheckContext<'_>,
        b: &Boundary,
        access: &ExternalAccess,
    ) -> bool {
        let marks = b.marks.callees.is_on() && b.forbids_access(cx, access);
        if b.allows_symbol(cx, &access.name) {
            if marks {
                b.mark_named(cx, &access.name, &access.name);
            }
            return true;
        }
        let class = self.0.get(&access.span).map(|(_, class)| *class);
        if let Some(class) = class.filter(|_| marks) {
            Self::mark(cx, b, class);
        }
        class.is_some()
    }

    fn mark(cx: &CheckContext<'_>, b: &Boundary, class: &str) {
        b.mark_named(cx, class, cx.decls.class_qualname(class).unwrap_or(class));
    }
}
