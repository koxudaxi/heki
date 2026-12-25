//! Imports of modules below a package of the project that no analyzed file defines: files an
//! ignore rule leaves out, and names that are wrong.

use super::{
    Breach, ImportContracts, Imported, Importer, Part, Side, Verdict, first_matched, taken_name,
};
use heki_effect::imports::{ImportGraph, ImportSite, ModuleRef, Target};
use heki_ir::walk::Answer;
use rustc_hash::FxHashSet;

impl ImportContracts<'_> {
    /// Why contract `c` forbids importing the missing module `name`: the contract names it as
    /// forbidden, or allows it only through a relative import. A contract that does neither does
    /// not judge the import: that the module is not among the allowed ones says nothing of one
    /// heki does not see.
    pub(super) fn forbids_missing(
        &self,
        c: usize,
        importer: &str,
        (name, site, by): (&str, &ImportSite, Option<Importer<'_>>),
        absolute: bool,
    ) -> Answer<Option<Breach>> {
        let module = Imported::named(name, true).at(site).by(by);
        if self.judges_missing(c, name) {
            Answer::Known(self.judge(c, importer, module, absolute, true))
        } else {
            Answer::Open
        }
    }

    /// Whether contract `c` judges importing the module `name` that heki does not see
    /// ([`Self::forbids_missing`]).
    pub(super) fn judges_missing(&self, c: usize, name: &str) -> bool {
        self.contracts[c].forbids()
            || first_matched(&self.matched(name), c, Side::Relative).is_some()
    }
}

/// What `site` loads where `name`, the module it imports, is missing: `from a.b import c` loads
/// `a.b`, of which `c` may be a name.
pub(super) fn missing_target(graph: &ImportGraph<'_>, site: &ImportSite, name: &str) -> Target {
    let (above, last) = name.rsplit_once('.').unwrap_or(("", name));
    let package = (graph.module(above).map(ModuleRef::Project))
        .filter(|&p| graph.analyzes(p) && taken_name(site, above) == Some(last));
    let submodule = name.to_owned();
    match package {
        Some(package) => Target::PackageOrSubmodule { package, submodule },
        None => Target::Missing(submodule),
    }
}

/// Whether the missing module that the `verdict` on a site is about is among those `told` for one
/// importer: a walk reaches no module without an analyzed file, so the nearest site that imports
/// one stands for it. A step past the importer (`by` is `None`) names the name it takes of a module
/// that is not forbidden as a whole, as the importer's own sites do.
pub(super) fn told_before(
    contracts: &ImportContracts<'_>,
    (c, by): (usize, Option<Importer<'_>>),
    (site, target): (&ImportSite, &Target),
    verdict: &mut Verdict,
    told: &mut FxHashSet<String>,
) -> bool {
    if let Verdict::Breaks(broken) = verdict
        && let [(name, _)] = &mut broken[..]
    {
        let known = matches!(target, Target::Module(_));
        let module = Imported::named(name, true).by(by);
        if !known && (contracts.violates(c, module, &contracts.matched(name))).is_some() {
            return !told.insert(name.clone());
        }
        if let (None, Some(taken)) = (by, taken_name(site, name)) {
            *name = format!("{name}.{taken}");
        }
    }
    false
}

impl Verdict {
    /// The verdict on an import of the one module `name`, which breaks the contract for `why`.
    pub(super) fn of(name: &str, why: Option<Breach>) -> Self {
        why.map_or(Self::Fine, |why| Self::Breaks(vec![(name.to_owned(), why)]))
    }
}

impl Part {
    /// The answer for the module `name`, which breaks the contract for `why`.
    pub(super) fn of(name: &str, why: Option<Breach>) -> Self {
        why.map_or(Self::Fine, |why| Self::Breaks(name.to_owned(), why))
    }
}
