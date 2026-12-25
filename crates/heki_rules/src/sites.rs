//! The call sites of a module as its rules look them up: by the function they are in and by the
//! instruction they are at, and those of the project by their caller.

use crate::{CheckContext, ModuleUnit, RuleSelection, eff_rules};
use heki_ast::Span;
use heki_effect::resolver::is_overload;
use heki_effect::{CallSite, FileSummary, FuncKey, ProjectIndex, func_qualname};
use heki_env::HekiConfig;
use heki_ir::IrFunction;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::path::Path;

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

/// `caller -> [(defining file, call site)]` (see [`CheckContext::sites_by_caller`]).
pub(crate) type SitesByCaller<'a> = FxHashMap<&'a FuncKey, Vec<(&'a Path, &'a CallSite)>>;

/// The call sites of every function `index` summarizes, with their file, keyed by caller, from
/// its defining file and in source order (the IR-free call graph the contract rules walk).
pub(crate) fn sites_by_caller(index: &ProjectIndex) -> SitesByCaller<'_> {
    by_caller(index, |file| &file.call_sites)
}

/// The reference sites of every summarized function by caller (`FileSummary::reference_sites`),
/// as [`sites_by_caller`] keeps the call sites.
fn reference_sites_by_caller(index: &ProjectIndex) -> SitesByCaller<'_> {
    by_caller(index, |file| &file.reference_sites)
}

/// The tables of the call sites and of the reference sites by caller that the checks of one
/// state of the index read ([`CheckExtras::sites`]): built once for them, not once per check.
#[derive(Clone)]
pub struct SharedSites<'a> {
    pub(crate) calls: SitesByCaller<'a>,
    /// The call sites of the callers with [`FileSummary::callbacks`], those between the others.
    with_callbacks: SitesByCaller<'a>,
    references: SitesByCaller<'a>,
}

impl<'a> SharedSites<'a> {
    /// The tables of `index`, when its checks under `config` and `selection` read them (`EFF201`
    /// searches the effect boundaries over them).
    pub fn of(
        index: &'a ProjectIndex,
        config: &HekiConfig,
        selection: &RuleSelection,
    ) -> Option<Self> {
        eff_rules::judges_effect_boundaries(config, selection).then(|| Self::new(index))
    }

    fn new(index: &'a ProjectIndex) -> Self {
        let calls = sites_by_caller(index);
        let mut with_callbacks = by_caller(index, FileSummary::callbacks);
        for (func, sites) in &mut with_callbacks {
            sites.extend(calls.get(func).into_iter().flatten());
            sites.sort_by_key(|(_, s)| s.span);
        }
        Self {
            calls,
            with_callbacks,
            references: reference_sites_by_caller(index),
        }
    }

    /// The calls of `func` an effect boundary follows, those a library makes for it included.
    pub(crate) fn followed(&self, func: &FuncKey) -> &[(&'a Path, &'a CallSite)] {
        (self
            .with_callbacks
            .get(func)
            .or_else(|| self.calls.get(func)))
        .map_or(&[], Vec::as_slice)
    }

    /// The functions `func` refers to without calling them.
    pub(crate) fn references(&self, func: &FuncKey) -> &[(&'a Path, &'a CallSite)] {
        self.references.get(func).map_or(&[], Vec::as_slice)
    }
}

fn by_caller<'a>(
    index: &'a ProjectIndex,
    sites: impl Fn(&'a FileSummary) -> &'a [CallSite],
) -> SitesByCaller<'a> {
    let mut out = SitesByCaller::default();
    for (path, file) in &index.files {
        for site in sites(file) {
            if index.file_of(&site.caller) == Some(path.as_path()) {
                out.entry(&site.caller)
                    .or_default()
                    .push((path.as_path(), site));
            }
        }
    }
    for sites in out.values_mut() {
        sites.sort_by_key(|(_, s)| s.span);
    }
    out
}

impl<'a> CheckContext<'a> {
    /// The call sites of the index by caller ([`sites_by_caller`]): the table the checks of this
    /// state share ([`CheckExtras::sites`]), else one built for this check.
    pub fn sites_by_caller(&self) -> Cow<'a, SitesByCaller<'a>> {
        match self.sites {
            Some(shared) => Cow::Borrowed(&shared.calls),
            None => Cow::Owned(sites_by_caller(self.index)),
        }
    }

    /// The tables the searches of the effect boundaries read, as [`Self::sites_by_caller`].
    pub(crate) fn searched_sites(&self) -> Cow<'a, SharedSites<'a>> {
        match self.sites {
            Some(shared) => Cow::Borrowed(shared),
            None => Cow::Owned(SharedSites::new(self.index)),
        }
    }

    /// The project functions some code hands on as values (a reference site of one that is no
    /// read only: an argument, a stored attribute, item, or global, a display a module binds to
    /// a name, a `return`; `FileSummary::reference_sites`): they have callers heki does not see.
    /// `counts` tells whether a function handing on another one counts.
    pub(crate) fn escaping_functions(
        &self,
        counts: impl Fn(&FuncKey, &FuncKey) -> bool,
    ) -> FxHashSet<FuncKey> {
        let handed_on = |site: &'a CallSite| {
            let callees = site.project_callees().iter().map(|bc| &bc.callee);
            callees.map(move |callee| (&site.caller, callee))
        };
        (self.index.files.values())
            .flat_map(|file| &file.reference_sites)
            .filter(|site| !site.is_read)
            .flat_map(handed_on)
            .filter(|(by, function)| counts(by, function))
            .map(|(_, function)| function.clone())
            .collect()
    }

    /// The reference sites of every summarized function ([`reference_sites_by_caller`]).
    pub fn reference_sites_by_caller(&self) -> SitesByCaller<'a> {
        reference_sites_by_caller(self.index)
    }
}
