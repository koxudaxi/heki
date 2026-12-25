//! Whether functions are pure, for `heki inspect`: what the search of an effect boundary
//! forbidding `pure` finds from each of them. The verdict and the boundary are one search with
//! one vocabulary, so they cannot disagree.

use super::{boundaries, search_unit};
use crate::{CheckContext, RuleConfigError, RuleSelection, Selectors, par};
use heki_ast::Span;
use heki_effect::{CallHop, FuncKey};
use heki_env::{EffectBoundaryRule, HekiConfig, LintConfig};
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// What a verdict of purity assumes.
pub const ASSUMES: &[&str] = &[
    "standard-library functions without an entry in the ecosystem catalog have no effects, but in modules that do I/O",
    "a change of a library's own state, of an object a library call returns, or made through a new object that keeps an older one, is not seen",
    "an attribute of an object of unknown class, or one named at run time, runs no code",
    "a value heki knows nothing of, handed over where a library takes text or a function (`re.sub`), is text",
    "a special method that an operator, a conversion, a hash or an ordering runs, or a builtin but `bytes`, `dir` and `divmod` on its arguments, is not seen",
];

/// Something a function does that `pure` forbids, or that heki cannot follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurityFound {
    /// What a report of the boundary names of it (`net`, `global-state`, `unknown:jinja2`).
    pub target: String,
    /// The calls from the function to it, the last the library call where one does it.
    pub chain: Vec<CallHop>,
    /// The file and the place in it.
    pub at: (PathBuf, Span),
    /// The parameter of the function changed there, for a change of one.
    pub param: Option<u8>,
}

impl PurityFound {
    /// Whether heki does not know what the code reached does, rather than knowing an effect.
    pub fn is_unknown(&self) -> bool {
        self.target == "unresolved-calls" || self.target.starts_with("unknown:")
    }
}

/// What a `pure` boundary finds from each function asked about: none for one of no checked file.
pub type Purities = BTreeMap<FuncKey, Vec<PurityFound>>;

/// The boundary whose reports the verdict stands on. It has no scope, so a search stops at no
/// function, and no allowance.
fn pure_boundary() -> EffectBoundaryRule {
    EffectBoundaryRule {
        name: "pure".to_owned(),
        forbid: vec!["pure".to_owned()],
        ..EffectBoundaryRule::default()
    }
}

/// `config` with the `pure` boundary beside its own: what the index `heki inspect` reads is
/// built for.
pub(crate) fn with_pure_boundary(config: &HekiConfig) -> HekiConfig {
    let mut config = config.clone();
    config.effect_boundaries.push(pure_boundary());
    config
}

/// The configuration and the rules of a check that runs the `pure` boundary alone.
pub(crate) fn pure_check(config: &HekiConfig) -> (HekiConfig, RuleSelection) {
    let mut config = config.clone();
    config.effect_boundaries = vec![pure_boundary()];
    let lint = LintConfig {
        select: Some(vec!["EFF201".to_owned()]),
        ..LintConfig::default()
    };
    let selection = RuleSelection::resolve(&lint, &Selectors::default()).expect("a rule's code");
    (config, selection)
}

/// What the boundary of [`pure_check`], the one `cx` runs, finds from the functions `keys`.
pub(crate) fn purities(
    cx: &CheckContext<'_>,
    keys: &Arc<FxHashSet<FuncKey>>,
) -> Result<Purities, RuleConfigError> {
    let call_edges = OnceLock::new();
    boundaries(cx, &call_edges)?;
    let sites = cx.searched_sites();
    let own = || {
        let mut own = boundaries(cx, &call_edges).expect("parsed above");
        for b in &mut own {
            b.starts = Some(Arc::clone(keys));
        }
        own
    };
    let searched = par::each_with(cx.units, own, |own, unit| {
        search_unit(cx, own, &sites, false, unit)
    });
    let checked: FxHashSet<_> = cx.units.iter().map(|u| u.input.path.as_path()).collect();
    let mut out: Purities = (keys.iter())
        .filter(|key| (cx.index.file_of(key)).is_some_and(|path| checked.contains(path)))
        .map(|key| (key.clone(), Vec::new()))
        .collect();
    for (searched, unit) in searched.into_iter().zip(cx.units) {
        let searched = searched?;
        for (report, shown) in searched.reports.into_iter().zip(searched.shown) {
            let key = FuncKey {
                module: unit.input.module_name.clone(),
                qualname: report.qualname,
            };
            let found = out.entry(key).or_default();
            for r in report.reached {
                found.extend(shown.iter().map(|s| PurityFound {
                    target: r.name.clone(),
                    chain: s.chain.clone(),
                    at: s.at.clone(),
                    param: s.param,
                }));
            }
        }
    }
    // What the function does before what heki does not know of it.
    for found in out.values_mut() {
        found.sort_by_key(PurityFound::is_unknown);
    }
    Ok(out)
}
