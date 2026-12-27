//! The index of a project whose contracts name modules outside it by their first names, which only
//! an index tells ([`modules_outside`]), under the contracts read so.

use super::{IndexFacts, Project, ProjectEnv};
use crate::outside_names::{foreseen_outside, modules_outside};
use crate::{RuleConfigError, RuleSelection};
use heki_effect::{ProjectDeclarations, ProjectDecls, ProjectIndex};
use std::collections::BTreeSet;
use std::sync::Arc;

impl Project {
    /// Read the contracts with the modules outside the project that `found` holds, or the
    /// foreseen ones: which they are is asked again of the index made with them.
    pub fn take_modules_outside(&mut self, found: Option<BTreeSet<String>>) {
        let foresee = || foreseen_outside(&self.env.cfg, &self.module_names(), &self.inputs());
        let outside = found.unwrap_or_else(foresee);
        self.env.cfg.sources.modules_outside = outside;
    }

    /// The index of the files with the facts `made` gives, against `declarations`, and its
    /// declarations. The summaries are made again when the index tells of other modules outside
    /// the project than foreseen.
    pub(super) fn index_settled(
        &mut self,
        made: impl Fn(&ProjectEnv) -> Result<IndexFacts, RuleConfigError>,
        declarations: &ProjectDeclarations,
        selection: &RuleSelection,
    ) -> Result<(ProjectIndex, Arc<ProjectDecls>), RuleConfigError> {
        self.take_modules_outside(None);
        let index = self.index_declared(made(&self.env)?, declarations);
        // Declarations made under another catalog are not those of the index
        // ([`Project::index_declared`]).
        let decls = if declarations.made_under(&self.env.kb) {
            Arc::clone(declarations.decls())
        } else {
            Arc::new(index.project_decls())
        };
        let outside = modules_outside(&self.env, &index, &decls, selection, None);
        if outside == self.env.cfg.sources.modules_outside {
            return Ok((index, decls));
        }
        drop(index);
        self.take_modules_outside(Some(outside));
        let index = self.index_declared(made(&self.env)?, declarations);
        Ok((index, decls))
    }
}
