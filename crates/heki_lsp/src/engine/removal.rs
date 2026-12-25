//! Taking a file out of the workspace.

use super::*;

impl Workspace {
    /// Drop a deleted file; returns the files it affects.
    pub fn remove(&mut self, path: &Path, texts: &RunTexts<'_>) -> Vec<PathBuf> {
        self.replace_file(path, None, false, texts)
    }

    /// Keep a file of the project that heki cannot read or parse as a module it knows nothing
    /// about, as `heki check` does: a name under it resolves to nothing, not to the catalog.
    /// Returns the files it affects.
    pub fn unreadable(&mut self, path: &Path, texts: &RunTexts<'_>) -> Vec<PathBuf> {
        let module = unread_module(path, &self.env.root, &self.env.layout);
        self.replace_file(path, Some(module), false, texts)
    }

    /// Take the file at `path` out when the workspace has it as another module than `module`: a
    /// link that leads to another file of the project now. What is known of the old module would
    /// stay otherwise. Returns the files that affects, `None` when the module is the same.
    pub(super) fn leave_module(
        &mut self,
        path: &Path,
        module: &str,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> Option<Vec<PathBuf>> {
        let held = self.files.get(path)?;
        (held.module_name != module).then(|| self.replace_file(path, None, in_round, texts))
    }

    /// Whether `path` leads to a file the workspace has under another path: `heki check` finds each
    /// file once, whatever leads to it.
    pub(super) fn links_to_held(&self, path: &Path) -> bool {
        let root = &self.env.root;
        let file = rel_posix(path, root);
        // The path of the file itself ends with its place in the project, however the root is
        // written.
        !path.ends_with(&file) && {
            let module = unread_module(path, root, &self.env.layout).module_name;
            (self.files.iter())
                .filter(|&(held, meta)| held != path && meta.module_name == module)
                .any(|(held, _)| rel_posix(held, root) == file)
        }
    }

    /// Take the link at `path` for what it is, no file of its own: the module it was is gone.
    pub(super) fn leave_link(&mut self, path: &Path, texts: &RunTexts<'_>) -> EditOutcome {
        let mut affected = self.remove(path, texts);
        affected.retain(|file| file != path);
        EditOutcome {
            affected,
            ..EditOutcome::default()
        }
    }

    /// Take the facts of `path` out of the index, leaving the module heki could not read in
    /// their place (`unread`) or nothing, and return the files that affects. `in_round` as
    /// for [`Self::summarize`].
    pub(super) fn replace_file(
        &mut self,
        path: &Path,
        unread: Option<UnreadModule>,
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> Vec<PathBuf> {
        let left = (unread.as_ref())
            .and_then(|m| self.leave_module(path, &m.module_name, in_round, texts));
        self.shown.remove(path);
        self.chain_reports.remove(path);
        self.example_reports.remove(path);
        self.withheld.remove(path);
        if let Some(kept) = &mut self.baseline_withheld {
            kept.remove(path);
        }
        self.check_reads.remove(path);
        self.check_failures.remove(path);
        self.unknown_reads.remove(path);
        let named_examples = self.files.get(path).is_some_and(|m| m.example_digest != 0);
        let module_name = match &unread {
            Some(m) => {
                let meta = FileMeta {
                    module_name: m.module_name.clone(),
                    shown_places: Some(no_places()),
                    example_digest: 0,
                    text_digest: None,
                };
                self.files.insert(path.to_path_buf(), meta);
                m.module_name.clone()
            }
            None => match self.files.remove(path) {
                Some(meta) => meta.module_name,
                None => return Vec::new(),
            },
        };
        let callers_before = self.caller_view(path);
        let chains_before = chain_facts(&self.index, path);
        let ecosystem_before = self.ecosystem_view(path);
        let update = match &unread {
            Some(m) => self.index.update_file(FileSummary::unread(m)),
            None => self.index.remove_file(path),
        };
        let mut change = match self.index.module_decls(&module_name) {
            Some(owner) => self.decls.replace(owner),
            None => self.decls.remove(&module_name),
        };
        change.files_changed();
        let shared_changed = if in_round {
            self.unjudge_shared();
            Vec::new()
        } else {
            self.rejudge_shared(&[], texts)
        };
        self.stats.indexed_files = self.index.files.len();
        let mut affected = self.affected_by(
            &update,
            &change,
            (&callers_before, &CallerView::new()),
            (&chains_before, &ChainFacts::new()),
            (&ecosystem_before, &EcosystemView::new()),
        );
        // The file's declarations are gone or unread: the summaries reading them are analyzed
        // again, with the other files affected.
        affected.extend(self.summaries_reading(&change));
        affected.extend(shared_changed);
        affected.extend(self.note_builtins(path, false));
        affected.extend(self.note_stale_writes(path));
        affected.extend(self.note_sentinel_tests(path));
        affected.extend(self.note_kept_removals(path));
        affected.extend(self.note_import_reports(update.imports_changed));
        if named_examples {
            affected.extend(self.example_reports.iter().cloned());
        }
        affected.extend(left.into_iter().flatten());
        let mut v: Vec<PathBuf> = affected.into_iter().collect();
        v.sort();
        self.stale.remove(path);
        self.stale.extend(v.iter().cloned());
        v
    }
}
