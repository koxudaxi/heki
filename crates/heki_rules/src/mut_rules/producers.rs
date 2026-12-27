//! The producers of read-only values `MUT202` and `MUT114` follow.

use super::{FunctionMatcher, Mut202Fn};
use crate::contract_view::sites::Noting;
use crate::{CheckContext, RuleConfigError, SitesBySpan, last_name};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::{CallSite, ContractSharing, EffectSummary, FuncKey, ProjectIndex, func_qualname};
use heki_env::HekiConfig;
use heki_ir::{Inst, InstKind, IrFunction};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

/// `readonly-returns` producers from the configuration.
#[derive(Debug)]
pub(crate) struct ReadOnlyProducers {
    /// Each producer pattern with its contract's place and `deep`.
    rules: Vec<(FunctionMatcher, u32, bool)>,
}

impl ReadOnlyProducers {
    pub fn new(config: &HekiConfig) -> Result<Self, RuleConfigError> {
        let mut rules = Vec::new();
        for (place, r) in config.readonly_returns.iter().enumerate() {
            let place = u32::try_from(place).unwrap_or(u32::MAX);
            for p in &r.producers {
                let matcher = FunctionMatcher::place(p, "readonly-returns.producers")?;
                rules.push((matcher.summarized(config), place, r.deep));
            }
        }
        Ok(Self { rules })
    }

    /// What the result of a project function (`fqn` and its `qualname`), an attribute of a
    /// class ([`ContractClass::member`]), or an external symbol (the symbol twice) shares under
    /// each contract whose producers name it, when one does.
    pub(crate) fn protecting(&self, fqn: &str, qualname: &str) -> Option<ContractSharing> {
        let naming = (self.rules.iter())
            .filter(|(p, ..)| p.names_def(fqn, qualname))
            .map(|&(_, place, deep)| (place, deep));
        Some(ContractSharing::produced(naming)).filter(|c| !c.is_empty())
    }

    /// Whether a producer names the function, attribute, or symbol, as for [`Self::protecting`].
    pub(crate) fn names(&self, fqn: &str, qualname: &str) -> bool {
        (self.rules.iter()).any(|(p, ..)| p.names_def(fqn, qualname))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

impl Mut202Fn<'_> {
    /// What the function, attribute, or symbol used at `span` shares as a producer
    /// ([`ReadOnlyProducers::protecting`]), which makes that use a place its contracts check.
    pub(super) fn declared(
        &self,
        (fqn, qualname): (&str, &str),
        span: Span,
    ) -> Option<ContractSharing> {
        let sharing = self.returns.producers.protecting(fqn, qualname)?;
        if let Some(noting) = Noting::of(self.cx) {
            for contract in sharing.places(|_| true) {
                let site = (self.key.fqn(), span);
                noting.note_places(("MUT202", contract as usize), false, [site]);
            }
        }
        Some(sharing)
    }

    /// Make `d` the report of a change that breaks `contracts`.
    pub(super) fn of_contracts(&self, d: &mut Diagnostic, contracts: &Vec<u32>) {
        d.contracts.clone_from(contracts);
        if let Some(noting) = Noting::of(self.cx) {
            noting.note_report(d, Arc::new([(self.key.fqn(), d.span)].into()));
        }
    }
}

/// What `MUT202` reads besides the function it checks: the declared producers, and the names of
/// the functions whose call yields a protected value as a property getter could (one returning
/// a protected value, an `@lru_cache` function, or a declared property). Reading a property is a
/// call of its getter; only these names are resolved. The names come from the summaries, so a
/// check reads no other module's declarations for them.
pub(crate) struct ReadOnlyReturns {
    pub(super) producers: ReadOnlyProducers,
    pub(super) getters: FxHashSet<String>,
}

/// Whether a call of the function with the summary `s` yields a protected value
/// ([`heki_effect::readonly::call_result`]).
fn returns_protected(s: &EffectSummary) -> bool {
    s.returns_protected.is_some() || s.result_cache.is_some() || s.returned_items.is_some()
}

impl ReadOnlyReturns {
    pub fn new(cx: &CheckContext<'_>) -> Result<Self, RuleConfigError> {
        let producers = ReadOnlyProducers::new(cx.config)?;
        let property = |k: &FuncKey, s: &EffectSummary| {
            cx.decls.module(&k.module).is_some_and(|m| {
                s.decorators.iter().any(|d| {
                    m.decorator_is(
                        d,
                        &["property", "cached_property"],
                        heki_ast::Branches::Every,
                    )
                })
            })
        };
        let getters = cx
            .index
            .files()
            .values()
            .flat_map(|f| &f.functions)
            .filter(|(k, s)| {
                returns_protected(s) || producers.names(&k.fqn(), &k.qualname) && property(k, s)
            })
            .map(|(k, _)| last_name(&k.qualname).to_owned())
            .collect();
        Ok(Self { producers, getters })
    }

    /// Whether a value of the function `f`, whose module's call sites are `sites`, may be a
    /// protected one. Every such value starts at a declared producer, at a read of an attribute
    /// with the name of a getter yielding one, or at a call of a function yielding one, which a
    /// site of the call names unless the types alone resolve it further
    /// ([`CheckContext::calls_beyond_sites`]). `called` keeps what the sites of a qualname tell:
    /// every lambda of a function has the same ones.
    pub fn may_reach<'f>(
        &self,
        index: &ProjectIndex,
        f: &'f IrFunction,
        sites: &SitesBySpan<'_>,
        called: &mut FxHashMap<&'f str, bool>,
    ) -> bool {
        let reads_getter = |inst: &Inst| {
            matches!(&inst.kind, InstKind::AttrLoad { attr, .. }
                if self.getters.contains(attr.as_str()))
        };
        let yields_one = |callee: &FuncKey| index.summary(callee).is_some_and(returns_protected);
        // Every callee is asked, the getters of the attributes read among them: the names in
        // `getters` say nothing of a function that yields no protected value yet, and the check
        // is made again when one starts to.
        let calls_one = *called.entry(func_qualname(f)).or_insert_with(|| {
            let callees = (sites.of(func_qualname(f)).all()).flat_map(CallSite::project_callees);
            callees.filter(|bc| yields_one(&bc.callee)).count() > 0
        });
        calls_one
            || !self.producers.is_empty()
            || (f.blocks.iter()).any(|b| b.insts.iter().any(reads_getter))
    }
}
