//! When a report of `IMP201` is exact: every import of its chain is a statement at the top level of
//! the module body, the first one or of a function body, that loads one file of the project. What is
//! left open makes the report heuristic and never takes it away.

use super::{Related, Run};
use crate::CheckContext;
use crate::premises::{
    ALLOWED_SUBMODULE, CONDITIONAL_IMPORT, IMPORT_BY_NAME, NO_ONE_FILE, OUTSIDE_THE_PROJECT,
    OpenCause, PACKAGE_OR_SUBMODULE,
};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord};
use heki_effect::imports::{ImportForm, ImportSite, Target, Timing, Unproved};
use heki_ir::walk::Answer;

impl Run<'_, '_, '_> {
    /// What the first import that is not established of the chain from `start`, a site of the module
    /// `m`, leaves open.
    pub(super) fn open_import(
        &self,
        (m, start): (u32, (&ImportSite, &Target)),
        chain: &[Related<'_>],
    ) -> Option<&'static OpenCause> {
        let steps = chain.iter().map(|step| match *step {
            Related::Hop(hop, _) => {
                let sites = self.graph.sites(hop.from);
                let (site, target) = &sites.expect("a chain steps from sites")[hop.site];
                (hop.from, (*site, target))
            }
            Related::Site(r, import, _) => (r, import),
        });
        // A step after the first runs whenever its module loads. The lazy ones, whose module loads
        // at a read of the name, are open.
        let runs = |step: usize, site: &ImportSite| {
            let timing = match step {
                0 => &[Timing::Body, Timing::Function][..],
                _ => &[Timing::Body],
            };
            site.top_level
                && !site.lazy
                && (timing.iter()).any(|timing| site.timing == Answer::Known(*timing))
        };
        (std::iter::once((m, start)).chain(steps).enumerate()).find_map(|(step, (m, import))| {
            match self.graph.unproved(m, import, self.cx.decls) {
                Some(Unproved::ByName) => Some(&IMPORT_BY_NAME),
                Some(Unproved::Outside) => Some(&OUTSIDE_THE_PROJECT),
                Some(Unproved::File) => Some(&NO_ONE_FILE),
                Some(Unproved::Submodule) => Some(&PACKAGE_OR_SUBMODULE),
                None => (!runs(step, import.0)).then_some(&CONDITIONAL_IMPORT),
            }
        })
    }

    /// `from package import name` loads the package before the submodule, and a report names the
    /// submodule for both. Where a walk of contract `c` from the importer `m` finds the module
    /// `broken`, the package, to break the contract and not the `target`, the report names a
    /// module the contract allows.
    pub(super) fn allowed_submodule(
        &self,
        c: usize,
        m: u32,
        target: &Target,
        broken: &str,
    ) -> Option<&'static OpenCause> {
        let named = target.certain()?;
        let breaks =
            self.graph.name(named) == broken || self.disallows(c, named, Some(self.importer(m)));
        (!breaks).then_some(&ALLOWED_SUBMODULE)
    }
}

/// Make the report `d` of `IMP201` heuristic for each cause of `open`, and record them.
pub(super) fn leave_open(cx: &CheckContext<'_>, d: &mut Diagnostic, open: &[&'static OpenCause]) {
    if open.is_empty() {
        return;
    }
    d.certainty = Certainty::Heuristic;
    if cx.open_premises {
        d.open_records = (open.iter())
            .map(|cause| OpenRecord::from(cause.open_at(None, None)))
            .collect();
    }
}

/// How the import at `site` is made, and when it runs: in the module body of `module` when it
/// is named (`None`: of the module the related location is in). A site of the module body that
/// may not run on every load (on a branch, in a class body) says so.
pub(super) fn when_text(site: &ImportSite, module: Option<&str>) -> String {
    let by_name = if site.form == ImportForm::ByName {
        " by name"
    } else {
        ""
    };
    let may = if site.unconditional {
        ""
    } else {
        " in code that may run"
    };
    let when = match (site.timing, module) {
        (Answer::Known(Timing::Body), Some(module)) => format!("{may} while `{module}` loads"),
        (Answer::Known(Timing::Body), None) => format!("{may} while it loads"),
        (Answer::Known(Timing::Lazy), _) => " at its first use".to_owned(),
        (Answer::Known(Timing::Function), Some(_)) => " when it runs".to_owned(),
        (Answer::Known(Timing::Function), None) => format!(" in `{}`", site.qualname),
        (Answer::Known(Timing::TypeChecking), _) => " under `TYPE_CHECKING`".to_owned(),
        (Answer::Open, _) => String::new(),
    };
    format!("{by_name}{when}")
}
