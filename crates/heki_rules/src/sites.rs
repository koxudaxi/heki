//! The call sites of a module as its rules look them up: by the function they are in and by the
//! instruction they are at.

use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_effect::resolver::is_overload;
use heki_effect::{CallSite, func_qualname};
use heki_ir::IrFunction;
use rustc_hash::FxHashMap;

/// The call sites of one module by caller qualname and span ([`CheckContext::sites_by_span`]):
/// a function's sites and the sites at one of its instructions are looked up, never scanned.
#[derive(Default)]
pub(crate) struct SitesBySpan<'a>(FxHashMap<&'a str, FxHashMap<Span, Vec<&'a CallSite>>>);

impl<'a> SitesBySpan<'a> {
    /// The call sites of the function `qualname`.
    pub(crate) fn of(&self, qualname: &str) -> FnSites<'_, 'a> {
        FnSites(self.0.get(qualname))
    }

    /// The call sites of `qualname` at `span`, in source order.
    pub(crate) fn at(&self, qualname: &str, span: Span) -> &[&'a CallSite] {
        self.of(qualname).at(span)
    }

    /// Every call site of the module.
    pub(crate) fn all(&self) -> impl Iterator<Item = &'a CallSite> + '_ {
        self.0
            .values()
            .flat_map(|by_span| by_span.values().flatten().copied())
    }
}

/// The call sites of one function by span ([`SitesBySpan::of`]).
#[derive(Clone, Copy)]
pub(crate) struct FnSites<'s, 'a>(Option<&'s FxHashMap<Span, Vec<&'a CallSite>>>);

impl<'s, 'a> FnSites<'s, 'a> {
    /// The sites at `span`, in source order.
    pub(crate) fn at(self, span: Span) -> &'s [&'a CallSite] {
        self.0
            .and_then(|by_span| by_span.get(&span))
            .map_or(&[], Vec::as_slice)
    }

    /// Every site of the function.
    pub(crate) fn all(self) -> impl Iterator<Item = &'a CallSite> + 's {
        self.0
            .into_iter()
            .flat_map(|by_span| by_span.values().flatten().copied())
    }
}

impl<'a> CheckContext<'a> {
    /// Whether the call sites of `f` do not tell all it may reach: the types alone may resolve
    /// a call of it to a project function none of the sites names
    /// ([`heki_effect::FileSummary::calls_beyond_sites`]), or its body has no sites of its own.
    /// Those of a class body are of the code running it, and a definition decorated with a name
    /// `overload` is summarized as a signature.
    pub(crate) fn calls_beyond_sites(&self, unit: &ModuleUnit<'_>, f: &IrFunction) -> bool {
        assert!(
            self.index.opt_in_facts().calls_beyond_sites,
            "`opt_in_facts` decides for the rules reading it"
        );
        let file = self.index.files.get(&unit.input.path);
        f.is_class_body
            || is_overload(f)
            || file.is_some_and(|file| file.calls_beyond_sites(func_qualname(f)))
    }

    /// Call sites of `unit` by caller qualname and span.
    pub(crate) fn sites_by_span(&self, unit: &ModuleUnit<'_>) -> SitesBySpan<'a> {
        let mut out = SitesBySpan::default();
        let file = self.index.files.get(&unit.input.path);
        for site in file.into_iter().flat_map(|f| &f.call_sites) {
            out.0
                .entry(site.caller.qualname.as_str())
                .or_default()
                .entry(site.span)
                .or_default()
                .push(site);
        }
        out
    }
}
