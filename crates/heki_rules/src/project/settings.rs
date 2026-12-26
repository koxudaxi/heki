//! The settings a project is checked by, as its configuration files write them.

use super::{ProjectEnv, ProjectError, ProjectOptions};
use crate::{RuleSelection, SelectionError, Selectors};
use heki_effect::ProjectTree;
use heki_env::{ConfigLayout, HekiConfig, TestFiles};
use std::path::PathBuf;

/// A project root, the file its configuration is read from, and the configuration.
pub type Settings = (PathBuf, Option<PathBuf>, HekiConfig);

impl<C> ProjectEnv<C> {
    /// The rules `selectors` select over the configuration, which then has what they ask of the
    /// project's lock file ([`HekiConfig::read_uv_lock`]).
    pub fn select(&mut self, selectors: &Selectors) -> Result<RuleSelection, SelectionError> {
        let selection = RuleSelection::resolve(&self.cfg.lint, selectors)?;
        if selection.is_enabled("IMP302") {
            self.cfg.read_uv_lock(&self.root);
        }
        Ok(selection)
    }
}

impl ProjectOptions<'_> {
    /// The project root, the file its configuration is read from, and the configuration.
    pub fn settings(&self) -> Result<Settings, ProjectError> {
        let root = self.root();
        let config_file = self.config_file_at(&root);
        let cfg = match (&config_file, self.config_text) {
            (Some(path), Some(text)) => ConfigLayout::of(path).parse(path, text, &root)?,
            (Some(path), None) => HekiConfig::load_from_file(path, &root)?,
            (None, _) => HekiConfig::default(),
        };
        Ok((root, config_file, cfg))
    }

    /// [`Self::settings`] as a run checks by them: with the test files the pytest settings name,
    /// and an error for a contract entry of a removed form and for a wrong effect boundary.
    pub fn configuration(&self) -> Result<Settings, ProjectError> {
        let (root, config_file, cfg) = self.settings()?;
        let removed = crate::unmatched::old_forms(&cfg);
        if !removed.is_empty() {
            let problem = crate::unmatched::removed_forms(removed, &root, config_file.as_deref());
            return Err(ProjectError::RemovedForms(Box::new(problem)));
        }
        crate::eff_rules::validate_boundaries(&cfg).map_err(Box::new)?;
        let tree = self.tree.unwrap_or(ProjectTree::disk());
        let test_files = TestFiles::read_in(&root, tree);
        Ok((root, config_file, HekiConfig { test_files, ..cfg }))
    }
}
