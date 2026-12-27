//! The contract tables that hold names (`org.{domain}.model.*`) in a project: written out for the
//! modules it has ([`heki_env::segments::with_names`]).

use super::{Project, ProjectEnv, ProjectError, ProjectFile, unread_module};
use crate::allowance_uses::par;
use heki_effect::{ModuleLayout, UnreadModule};

/// The names of the modules of `files`, and of those heki could not read.
pub(super) fn modules_of<'f, T>(
    files: &'f [ProjectFile<T>],
    unread: &'f [UnreadModule],
) -> Vec<&'f str> {
    (files.iter().map(|f| f.module_name.as_str()))
        .chain(unread.iter().map(|m| m.module_name.as_str()))
        .collect()
}

impl<C> ProjectEnv<C> {
    /// Write the tables that hold names out as the contracts they stand for among `modules`. A
    /// project that `follows_edits` keeps the error of the modules it has, which the next may
    /// end ([`heki_env::ConfigSources::names_fault`]).
    pub(super) fn write_names_out(
        &mut self,
        modules: &[&str],
        follows_edits: bool,
    ) -> Result<(), ProjectError> {
        if let Some(out) = heki_env::segments::with_names(&self.cfg, modules) {
            self.cfg = out;
        }
        match self.cfg.sources.names_fault() {
            Some(fault) if !follows_edits => Err(fault.into()),
            _ => Ok(()),
        }
    }
}

impl Project {
    /// The names of its modules, those heki could not read among them.
    pub(crate) fn module_names(&self) -> Vec<&str> {
        modules_of(&self.files, &self.unread)
    }

    /// The project with `src` set to `roots`, its files named as `heki check` names them under
    /// that setting. Each file is parsed again: a module's name decides what its relative imports
    /// name. A file that parsed parses again, as its text is the same.
    pub fn with_src(self, roots: Vec<String>) -> Result<Project, ProjectError> {
        let runtime = self.env.runtime;
        let (mut sources, parses) = self.split_parses();
        drop(parses);
        let env = &mut sources.env;
        env.cfg = env.cfg.as_written().clone();
        env.cfg.src = Some(roots);
        env.layout = ModuleLayout::detect(&env.root, &env.cfg);
        let renamed: Vec<ProjectFile<()>> = (std::mem::take(&mut sources.files).into_iter())
            .map(|f| ProjectFile::new(&f.path, f.rel, f.source, &env.layout, &env.cfg.test_files))
            .collect();
        sources.unread = (sources.errors.iter())
            .map(|e| unread_module(&e.path, &env.root, &env.layout))
            .collect();
        env.write_names_out(&modules_of(&renamed, &sources.unread), false)?;
        let mut syntax = Vec::new();
        let mut project = sources.map_files(|_| {
            (par::each(renamed, |f| f.parse(runtime)).into_iter())
                .filter_map(|parsed| parsed.map_err(|e| syntax.push(e)).ok())
                .collect()
        });
        debug_assert!(syntax.is_empty(), "a file that parsed parses again");
        project.note_left_out();
        Ok(project)
    }
}
