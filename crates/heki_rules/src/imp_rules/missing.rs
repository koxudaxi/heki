//! Imports of modules below a package of the project that no analyzed file defines: files an
//! ignore rule leaves out, and names that are wrong.

use super::{
    Breach, ImportContracts, Imported, Importer, Part, Reach, Run, Side, Verdict, first_matched,
    taken_name,
};
use heki_effect::imports::{ImportSite, Named, Target};
use heki_effect::resolver::FromImport;
use heki_effect::{ModuleFound, ProjectDecls};
use heki_ir::walk::Answer;
use rustc_hash::FxHashSet;
use std::borrow::Cow;

/// Whether `from package import name` loads the module `package.name`, a file of the project
/// that no analyzed file defines: the package binds the name to nothing else.
fn loads_left_out(decls: &ProjectDecls, package: &str, name: &str) -> bool {
    decls.module(package).is_some()
        && decls.from_import(package, name) == FromImport::Submodule
        && !decls.plain_hook_serves(package, name)
        && is_left_out(decls, &format!("{package}.{name}"))
}

/// Whether the contract entry `text` names a module of the project that is not analyzed, where it
/// may be a name of the package above it too.
pub(super) fn names_left_out(text: &str, decls: Option<&ProjectDecls>) -> bool {
    let (package, name) = text.rsplit_once('.').unwrap_or_default();
    decls.is_some_and(|decls| {
        (decls.module(package)).is_some_and(|m| m.may_bind(name))
            && loads_left_out(decls, package, name)
    })
}

/// Whether the project has the module `name` in a file that is not analyzed.
fn is_left_out(decls: &ProjectDecls, name: &str) -> bool {
    decls.module(name).is_none() && decls.module_found(name) == ModuleFound::File
}

/// Whether the import at `site` names a module below `name`, which it loads first.
fn is_above(name: &str, site: &ImportSite) -> bool {
    let below = |m: &str| {
        m.strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('.'))
    };
    matches!(&site.modules, Answer::Known(named)
        if named.iter().any(|n| matches!(n, Named::Module(m) if below(m))))
}

impl Run<'_, '_, '_> {
    /// Whether contract `c` takes `name`, which code reads by value, for a module of the project.
    pub(super) fn of_project(&self, c: usize, name: &str) -> bool {
        self.graph.module(name).is_some()
            || self.contracts.judges_missing(c, name) && is_left_out(self.cx.decls, name)
    }

    /// What an import of `target` loads, given what the run leaves out: a `from` import of a
    /// module that no analyzed file defines loads what an `import` of it does.
    pub(super) fn loaded<'t>(&self, target: &'t Target) -> Cow<'t, Target> {
        if let Target::PackageOrSubmodule { package, submodule } = target
            && self.graph.module(submodule).is_none()
            && let (package, Some((_, name))) =
                (self.graph.name(*package), submodule.rsplit_once('.'))
            && loads_left_out(self.cx.decls, package, name)
        {
            return Cow::Owned(Target::Missing(submodule.clone()));
        }
        Cow::Borrowed(target)
    }

    /// [`Self::loaded`] for the judgment of contract `c` on the import itself: one that does not
    /// judge a module left out ([`ImportContracts::judges_missing`]) judges the package.
    pub(super) fn judged<'t>(&self, c: usize, target: &'t Target) -> Cow<'t, Target> {
        let loaded = self.loaded(target);
        match &*loaded {
            Target::Missing(name) if !self.contracts.judges_missing(c, name) => {
                Cow::Borrowed(target)
            }
            _ => loaded,
        }
    }

    /// The packages left out of the run that an import of `target` at `site` of `importer` loads
    /// first, outermost first: a walk of contract `c` reaches them as it does analyzed ones,
    /// unless it stops at the import.
    pub(super) fn left_out_above(
        &self,
        c: usize,
        importer: &str,
        (site, target): (&ImportSite, &Target),
    ) -> Vec<Target> {
        let Target::Missing(name) = target else {
            return Vec::new();
        };
        if self.contracts.contracts[c].reach == Reach::Statement {
            return Vec::new();
        }
        let above = name.match_indices('.').map(|(dot, _)| &name[..dot]);
        let above = above.filter(|name| is_left_out(self.cx.decls, name));
        let above: Vec<_> = above.map(|name| Target::Missing(name.to_owned())).collect();
        let stops = || {
            let module = Imported::named(name, true).at(site);
            self.contracts.cuts(c, importer, module, None).is_some()
        };
        if above.is_empty() || stops() {
            return Vec::new();
        }
        above
    }
}

impl ImportContracts<'_> {
    /// Whether contract `c` judges an import of `name`, a module no analyzed file defines: it
    /// forbids modules, or allows this one only through a relative import.
    fn judges_missing(&self, c: usize, name: &str) -> bool {
        let relative = || first_matched(&self.matched(name), c, Side::Relative).is_some();
        self.contracts[c].forbids() || relative()
    }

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
            let absolute = absolute && !is_above(name, site);
            Answer::Known(self.judge(c, importer, module, absolute, true))
        } else {
            Answer::Open
        }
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
