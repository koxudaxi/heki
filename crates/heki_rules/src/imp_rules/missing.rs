//! Imports of modules below a package of the project that no analyzed file defines: files an
//! ignore rule leaves out, and names that are wrong.

use super::{
    Breach, ImportContracts, Imported, Importer, Part, Run, Side, Verdict, first_matched,
    taken_name,
};
use heki_effect::imports::{ImportSite, ModuleRef, Target};
use rustc_hash::FxHashSet;

impl Run<'_, '_, '_> {
    /// Whether contract `c` judges every module that `target` may be: one that the run leaves out
    /// as a missing one ([`ImportContracts::judges_missing`]).
    pub(super) fn judges(&self, c: usize, target: &Target) -> bool {
        match target {
            Target::Module(module @ ModuleRef::LeftOut(_)) => {
                (self.contracts).judges_missing(c, self.graph.name(*module))
            }
            Target::AnyOf(targets) => targets.iter().all(|target| self.judges(c, target)),
            _ => true,
        }
    }

    /// Whether contract `c` judges an import of `target` past the importer at its site. A module is
    /// judged where the walk reaches it, unless the contract forbids names: only the site says
    /// which name it takes. heki does not know the names of a module that the run leaves out: one
    /// that is forbidden as a whole stands for them.
    pub(super) fn judges_past(&self, c: usize, target: &Target) -> bool {
        match target {
            Target::Module(module @ ModuleRef::LeftOut(_)) => !self.disallows(c, *module, None),
            Target::Module(_) => self.contracts.contracts[c].forbidden.names(),
            _ => true,
        }
    }
}

impl ImportContracts<'_> {
    /// Whether contract `c` judges an import of `name`, a module that no analyzed file defines: it
    /// forbids modules, or allows this one only through a relative import. That the module is not
    /// among the allowed ones says nothing of one heki does not see.
    pub(super) fn judges_missing(&self, c: usize, name: &str) -> bool {
        self.contracts[c].forbids()
            || first_matched(&self.matched(name), c, Side::Relative).is_some()
    }
}

/// Whether the missing module that the `verdict` on a site is about is among those `told` for one
/// importer: a walk reaches no module that heki finds no file of, so the nearest site that imports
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
