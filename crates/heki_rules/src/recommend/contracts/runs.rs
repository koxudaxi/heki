//! The runs that judge the contracts of the candidates: the contract trial, the pattern trial,
//! and the verification run. Each is `heki check` with other contracts and rules, on the same
//! files against the same declarations.
//!
//! Contracts and rules only add facts to a local summary, each contract the accesses of the names
//! it lists, and a rule judges by its own contracts. One set of summaries, made with every
//! contract the runs may declare for every rule they may run, serves them all: a run propagates
//! it with its own contracts and rules ([`IndexFiles::build_for`]).

use super::{Entry, Generated};
use crate::allowance_uses::AllowanceUses;
use crate::project::{Facts, IndexFacts, Indexed, Project};
use crate::recommend::RecommendError;
use crate::{RuleConfigError, RuleSelection};
use heki_diagnostics::Diagnostic;
use heki_effect::{Contracts, IndexFiles, ProjectDeclarations, ProjectIndex};
use heki_env::HekiConfig;
use std::sync::Arc;

/// The runs over one project.
pub(in crate::recommend) struct ContractRuns<'d> {
    /// The project's declarations under its own catalog.
    declarations: &'d ProjectDeclarations,
    /// The configuration declaring every contract a run may, and the rules a run may run, which
    /// the first run takes to make the summaries.
    every: Option<(HekiConfig, Vec<String>)>,
    /// The index of the last run, which holds the summaries, with what they were made with. A
    /// run that cannot use them leaves none: it and those after it make their own.
    last: Option<(ProjectIndex, Shape)>,
}

/// What the contracts of a run change in the local summaries, or in how they propagate, besides
/// the accesses kept for the names they list: runs share the summaries made with the same.
type Shape = Option<[bool; 4]>;

fn shape(contracts: Option<&dyn Contracts>) -> Shape {
    contracts.map(|c| {
        let bases = c.reference_bases();
        [c.ownership(), c.references(), bases, c.reference_reads()]
    })
}

/// What a run gives: the project with its configuration back, and the reports inline
/// suppressions keep and drop.
type Judged = (Project, Vec<Diagnostic>, Vec<Diagnostic>);

impl<'d> ContractRuns<'d> {
    /// The runs that judge `generated`, and the import walls `trial` declares, on a project with
    /// the declarations `declarations`: the contract trial with the configuration `trial`, a
    /// pattern trial of the class patterns that may stand for the candidates, and a verification
    /// run of either, with the rules `codes`.
    pub fn of(
        declarations: &'d ProjectDeclarations,
        generated: &Generated,
        trial: &HekiConfig,
        codes: Vec<String>,
    ) -> Self {
        let mut every = trial.clone();
        for candidate in &generated.candidates {
            let (Entry::Write(_) | Entry::Read(_), Some((class, ..))) =
                (&candidate.entry, &candidate.attribute)
            else {
                continue;
            };
            let mut entry = candidate.entry.clone();
            entry.set_subjects(vec![generated.classes[class].pattern(entry.kind())]);
            entry.set_unresolved(true);
            entry.declare_in(&mut every);
        }
        Self {
            declarations,
            every: Some((every, codes)),
            last: None,
        }
    }

    /// The local summaries the runs propagate: made by the first one, then taken from the last.
    /// `None` when there are none, or the declarations are not those of the project's catalog,
    /// which each run reads from the disk again ([`Project::set_config`]).
    fn summaries(
        &mut self,
        project: &mut Project,
    ) -> Result<Option<(IndexFiles, Shape)>, RecommendError> {
        let Some((cfg, codes)) = self.every.take() else {
            let last = self.last.take();
            return Ok(last.map(|(index, made_with)| (index.into_files(), made_with)));
        };
        let own = project.set_config(cfg)?;
        let env = &project.env;
        let selection = RuleSelection::of_codes(&env.cfg.lint, codes)?;
        let facts = IndexFacts::of(Facts::Check, &env.cfg, &env.kb, &selection, None)?;
        let made_with = shape(facts.contracts.as_deref());
        let files = self.declarations.made_under(&env.kb).then(|| {
            IndexFiles::summarized(
                &project.inputs(),
                self.declarations,
                &env.kb,
                Some(&env.soundness_kb),
                facts.contracts,
                facts.opt_in,
            )
        });
        project.set_config(own)?;
        Ok(files.map(|files| (files, made_with)))
    }

    /// `project` analyzed as `heki check` would with the configuration `cfg` in place of its own,
    /// running the rules `codes`; `read` is given the run before its index goes on to the next.
    pub fn run_declaring(
        &mut self,
        mut project: Project,
        cfg: HekiConfig,
        codes: &[&str],
        read: impl FnOnce(&Indexed) -> Result<(), RuleConfigError>,
    ) -> Result<Judged, RecommendError> {
        let summaries = self.summaries(&mut project)?;
        let own = project.set_config(cfg)?;
        let env = &project.env;
        let codes = codes.iter().map(|c| (*c).to_owned()).collect();
        let selection = RuleSelection::of_codes(&env.cfg.lint, codes)?;
        let facts = IndexFacts::of(Facts::Check, &env.cfg, &env.kb, &selection, None)?;
        let made_with = shape(facts.contracts.as_deref());
        let usable = summaries
            .filter(|(_, with)| *with == made_with && self.declarations.made_under(&env.kb));
        let shared = usable.is_some();
        let run = if let Some((files, _)) = usable {
            Indexed {
                allowance_uses: AllowanceUses::of(&env.cfg, &selection),
                decls: Arc::clone(self.declarations.decls()),
                project,
                selection,
                snapshot: None,
                index: files.build_for(facts.contracts, facts.typed_writes, facts.opt_in),
                kept: None,
            }
        } else {
            Indexed::build_declared(project, selection, None, Facts::Check, self.declarations)?
        };
        let rules = heki_ir::walk::phase("rules");
        let (kept, suppressed) = run.diagnose_with_suppressed()?;
        drop(rules);
        read(&run)?;
        let Indexed {
            mut project, index, ..
        } = run;
        self.last = shared.then_some((index, made_with));
        project.set_config(own)?;
        Ok((project, kept, suppressed))
    }
}
