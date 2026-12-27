//! Files of the workspace that changed together, put in place together: an edit is the case of
//! one file, and a round of re-analyses takes all files its edits reach at once.

use super::*;
use heki_effect::{ClassFamilies, FileNow, IncrementalUpdate, ModuleInput, ModuleText};
use heki_rules::walks_imports;

/// How many of the files put in place together stay parsed until their summaries are made. The
/// others are parsed again for each step, so what a round holds does not grow with their number.
const KEPT_PARSED: usize = 64;

/// What a re-analysis finds at the path of a file.
pub(super) enum Found {
    Text(Box<FoundText>),
    /// A module heki knows nothing about: it cannot read or parse the file, which may patch
    /// `builtins` all the same ([`FileError::may_patch_builtins`]).
    Unread {
        module: UnreadModule,
        patches_builtins: bool,
    },
    /// No file any more.
    Gone,
}

/// The text of a file that parses.
pub(super) struct FoundText {
    path: PathBuf,
    source: String,
    module_name: String,
    patches_builtins: bool,
    parsed: Option<ParsedFile>,
}

impl FoundText {
    fn new(parsed: ParsedFile) -> Self {
        Self {
            path: parsed.path.clone(),
            source: parsed.source.clone(),
            module_name: parsed.module_name.clone(),
            patches_builtins: parsed.patches_builtins(),
            parsed: Some(parsed),
        }
    }
}

/// A text with what parsing it takes.
struct Parsing<'a> {
    text: &'a FoundText,
    env: &'a ProjectEnv,
}

impl ModuleText for Parsing<'_> {
    fn module_name(&self) -> &str {
        &self.text.module_name
    }

    fn size(&self) -> usize {
        self.text.source.len()
    }

    fn with_input<T: Send>(&self, read: impl FnOnce(&ModuleInput<'_>) -> T) -> T {
        if let Some(parsed) = &self.text.parsed {
            return read(&parsed.input());
        }
        let parsed = parse_in(self.env, &self.text.path, &self.text.source);
        read(&parsed.expect("the text parsed when it was found").input())
    }
}

impl Found {
    fn now<'a>(&'a self, env: &'a ProjectEnv) -> FileNow<'a, Parsing<'a>> {
        match self {
            Self::Text(text) => FileNow::Text(Parsing { text, env }),
            Self::Unread { module, .. } => FileNow::Unread(module),
            Self::Gone => FileNow::Gone,
        }
    }

    fn module(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(&text.module_name),
            Self::Unread { module, .. } => Some(&module.module_name),
            Self::Gone => None,
        }
    }

    fn text(&self) -> Option<&FoundText> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    fn patches_builtins(&self) -> bool {
        match self {
            Self::Text(text) => text.patches_builtins,
            Self::Unread {
                patches_builtins, ..
            } => *patches_builtins,
            Self::Gone => false,
        }
    }

    fn parsed(&self) -> Option<&ParsedFile> {
        self.text()?.parsed.as_ref()
    }
}

/// The other files a change of files affects.
#[derive(Default)]
pub(super) struct Affected {
    /// The files whose summaries read what changed ([`EditOutcome::affected`]).
    reanalyzed: Vec<PathBuf>,
    /// The others, whose checks only may change ([`EditOutcome::rechecked`]).
    rechecked: Vec<PathBuf>,
}

/// What a change of files changed ([`Workspace::put`]).
#[derive(Default)]
struct Reanalyzed {
    summary_changed: bool,
    decls_changed: bool,
    structure_changed: bool,
}

impl Workspace {
    /// Re-analyze an edited file: update its summary (Early Cutoff when no fact changed) and
    /// return its diagnostics plus the other files that need re-analysis. The text the file's
    /// facts already come from, when no change left them out of date, is only checked: a
    /// re-analysis would change nothing. A file that does not parse stays in the index as a
    /// module heki knows nothing about ([`Self::unreadable`]).
    pub fn edit(&mut self, path: &Path, text: &str, texts: &RunTexts<'_>) -> EditOutcome {
        let parsed = self.parse(path, text);
        if self.holds(path, text) {
            let parsed = parsed.expect("the index took its facts from this text");
            self.stats.last_summary_changed = false;
            self.stats.last_decls_changed = false;
            self.stats.last_structure_changed = false;
            return EditOutcome {
                diagnostics: self.check(&parsed, texts),
                ..EditOutcome::default()
            };
        }
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(e) => {
                return EditOutcome {
                    diagnostics: self.file_report(&e),
                    ..self.unreadable(path, &e, texts)
                };
            }
        };
        let files = [(
            path.to_path_buf(),
            Found::Text(Box::new(FoundText::new(parsed))),
        )];
        let (affected, update) = self.put(&files, false, texts);
        self.stats.edited_reanalyses += 1;
        self.stats.last_summary_changed = update.summary_changed;
        self.stats.last_decls_changed = update.decls_changed;
        self.stats.last_structure_changed = update.structure_changed;
        let parsed = files[0].1.parsed().expect("the file parsed");
        EditOutcome {
            diagnostics: self.check(parsed, texts),
            affected: affected.reanalyzed,
            rechecked: affected.rechecked,
            ..EditOutcome::default()
        }
    }

    /// Drop a deleted file; returns the files it affects.
    pub fn remove(&mut self, path: &Path, texts: &RunTexts<'_>) -> EditOutcome {
        self.put_facts_out(path, Found::Gone, texts)
    }

    /// Keep a file of the project that heki cannot read or parse as a module it knows nothing
    /// about, as `heki check` does: a name under it resolves to nothing, not to the catalog.
    /// Returns the files it affects.
    pub fn unreadable(
        &mut self,
        path: &Path,
        error: &FileError,
        texts: &RunTexts<'_>,
    ) -> EditOutcome {
        self.put_facts_out(path, self.found_unread(path, error), texts)
    }

    fn found_unread(&self, path: &Path, error: &FileError) -> Found {
        Found::Unread {
            module: self.unread(path),
            patches_builtins: error.may_patch_builtins(),
        }
    }

    fn put_facts_out(&mut self, path: &Path, now: Found, texts: &RunTexts<'_>) -> EditOutcome {
        let (affected, _) = self.put(&[(path.to_path_buf(), now)], false, texts);
        EditOutcome {
            affected: affected.reanalyzed,
            rechecked: affected.rechecked,
            ..EditOutcome::default()
        }
    }

    /// The module of the file at `path` when heki cannot read it.
    fn unread(&self, path: &Path) -> UnreadModule {
        unread_module(path, &self.env.root, &self.env.layout)
    }

    /// Whether the facts of `path` in the index come from `text`, and no change since left them
    /// out of date.
    fn holds(&self, path: &Path, text: &str) -> bool {
        !self.stale.contains(path) && self.took(path, text)
    }

    /// Whether the latest analysis of `path` read `text`, the text its facts in the index come
    /// from.
    pub fn took(&self, path: &Path, text: &str) -> bool {
        self.files.get(path).and_then(|m| m.text_digest) == Some(text_digest(text))
    }

    /// Put the changed `files`, each named once, in place together without checking them: the
    /// other files that affects, and what changed. Their declarations change at once
    /// ([`ProjectIndex::redeclare`]), so none of them is analyzed again for what another of
    /// them changed. In a round of re-analyses (`in_round`) what the whole index decides (the
    /// judgments over it, [`Self::unjudge_shared`], and the files reporting on imports) is left
    /// to its end.
    ///
    /// The other files are those whose latest checks read what the change of `files` changed
    /// ([`Self::reading`]), and those that read of the whole project what differs after it.
    fn put(
        &mut self,
        files: &[(PathBuf, Found)],
        in_round: bool,
        texts: &RunTexts<'_>,
    ) -> (Affected, Reanalyzed) {
        let files: Vec<&(PathBuf, Found)> = (files.iter())
            .filter(|(path, found)| !matches!(found, Found::Gone) || self.files.contains_key(path))
            .collect();
        if files.is_empty() {
            return Default::default();
        }
        let accessors = |this: &Self| -> Vec<AccessorWrites> {
            let held = |path: &PathBuf| this.index.files().get(path);
            (files.iter())
                .map(|(path, _)| AccessorWrites::of(held(path)))
                .collect()
        };
        let before = accessors(self);
        let were_open = self.hand_ons_open();
        let now: Vec<_> = (files.iter())
            .map(|(path, found)| (path.as_path(), found.now(&self.env)))
            .collect();
        let mut redeclared = self.index.redeclare(
            &now,
            &self.env.kb,
            Some(&self.env.soundness_kb),
            &mut self.decls,
        );
        let asked = ClassFamilies::asked();
        if self.check_reads.reading(&asked).next().is_some() {
            let paths: Vec<&Path> = now.iter().map(|(path, _)| *path).collect();
            redeclared.note_families(&self.index, &paths, &self.decls);
        }
        let (mut change, summaries, restructured) = redeclared.into_parts();
        let paths = files.iter().map(|(path, _)| path.clone());
        let update = self.index.update_files(paths.zip(summaries).collect());
        self.stats.indexed_files = self.index.files().len();
        // What the checks of other files read of the project besides its declarations: which
        // files there are, their imports, and what the accessors of properties write.
        let there = |(path, found): &&(PathBuf, Found)| {
            (self.files.get(path).zip(found.text()))
                .is_some_and(|(held, now)| held.module_name == now.module_name)
        };
        if update.imports_changed || !files.iter().all(there) {
            change.files_changed();
        }
        for (before, after) in before.iter().zip(&accessors(self)) {
            change.extend(before.changes(after));
        }
        let mut affected: FxHashSet<PathBuf> = self
            .note_files(&files, &update.changed)
            .into_iter()
            .collect();
        if were_open != self.hand_ons_open() {
            affected.extend(self.files.keys().cloned());
        }
        // The reports over the whole index hold places, which each check renders from the texts:
        // they change with the index, not with lines that moved. When the facts of the files
        // only moved with their texts, so do those reports.
        if !update.files.is_empty() || !change.is_empty() {
            let kept = change.is_empty() && !restructured;
            if !(kept && self.relocate_shared(&update.files, texts)) {
                self.unjudge_shared();
            }
            if !in_round {
                let units: Vec<ModuleUnit<'_>> = (files.iter())
                    .filter_map(|(_, found)| Some(found.parsed()?.unit()))
                    .collect();
                affected.extend(self.judge_changes(&units, texts));
            }
        }
        if in_round {
            self.import_targets_moved |= update.imports_changed;
        } else {
            affected.extend(self.note_import_reports(update.imports_changed));
        }
        affected.extend(self.reading(&update, &change));
        // A file whose declarations are gone or unread, or that read the changed ones, is
        // analyzed again. The changed files read the declarations as they are now.
        let mut reanalyzed = self.summaries_reading(&change);
        for (path, _) in &files {
            reanalyzed.remove(path);
            affected.remove(path);
            self.stale.remove(path);
        }
        let mut rechecked: Vec<PathBuf> = (affected.into_iter())
            .filter(|p| !reanalyzed.contains(p))
            .collect();
        let mut reanalyzed: Vec<PathBuf> = reanalyzed.into_iter().collect();
        rechecked.sort();
        reanalyzed.sort();
        self.stale
            .extend(reanalyzed.iter().chain(&rechecked).cloned());
        let changed = Reanalyzed {
            summary_changed: update.summary_changed,
            decls_changed: !change.is_empty(),
            structure_changed: restructured,
        };
        let affected = Affected {
            reanalyzed,
            rechecked,
        };
        (affected, changed)
    }

    /// The files whose latest checks read what `update` changed of the functions, or the
    /// declarations `change`, and those of the functions whose facts changed with it.
    fn reading(&self, update: &IncrementalUpdate, change: &DeclKeys) -> FxHashSet<PathBuf> {
        // The functions whose facts changed include the other members of a call cycle through
        // the file: their own reports (`MUT103` against the snapshot, ...) read them.
        let mut reading: FxHashSet<PathBuf> = (update.changed.iter())
            .filter_map(|k| self.index.file_of(k).map(Path::to_path_buf))
            .collect();
        for changed in [change, &update.functions] {
            reading.extend(self.check_reads.reading(changed).cloned());
        }
        if update.imports_changed && walks_imports(&self.env.cfg, &self.selection) {
            reading.extend(self.walking_importers());
        }
        reading
    }

    /// Look again for the modules that no file of the project defines and an import still finds
    /// ([`data_directories`], with `tree`); returns the files whose checks that affects. A change
    /// of files that are no modules, or the deletion of a module, can change them.
    pub fn note_data_directories(&mut self, tree: &ProjectTree) -> Vec<PathBuf> {
        let (env, selection, files) = (&self.env, &self.selection, modules_of(&self.files));
        let held = data_directories(env, selection, self.snapshot.as_ref(), files, tree);
        let change = self.decls.set_data_directories(held);
        if !change.is_empty() && walks_imports(&self.env.cfg, &self.selection) {
            self.unjudge_shared();
        }
        self.check_reads.reading(&change).cloned().collect()
    }

    /// The files of the modules an `import-boundaries` contract walking imports judges.
    fn walking_importers(&self) -> Vec<PathBuf> {
        let modules = (self.files.iter()).map(|(path, meta)| (meta.module_name.as_str(), path));
        heki_rules::walking_importers(&self.env.cfg, modules)
            .expect("invalid contract options fail `Workspace::load`")
            .into_iter()
            .cloned()
            .collect()
    }

    /// Record what is known of the changed `files`, whose facts the index holds, and of those of
    /// the functions `changed` with them; returns the files that affects.
    fn note_files(&mut self, files: &[&(PathBuf, Found)], changed: &[FuncKey]) -> Vec<PathBuf> {
        let known: Vec<Option<FileMeta>> = (files.par_iter())
            .map(|(path, found)| self.known(path, found))
            .collect();
        let mut placed_otherwise = FxHashSet::default();
        let mut modules = FxHashSet::default();
        let mut examples_moved = false;
        for ((path, found), now) in files.iter().zip(known) {
            // The new summary records what it read of the declarations.
            self.unknown_reads.remove(path);
            if found.text().is_none() {
                self.forget_check(path);
            }
            let left = (self.files.get(path).zip(found.module()))
                .is_some_and(|(before, now)| before.module_name != now);
            modules.extend(self.files.get(path).map(|file| file.module_name.clone()));
            modules.extend(found.module().map(str::to_owned));
            let (places, digest) =
                (now.as_ref()).map_or((None, 0), |now| (now.shown_places, now.example_digest));
            let before = match now {
                Some(now) => self.files.insert(path.clone(), now),
                None => self.files.remove(path),
            };
            if left || (before.as_ref()).is_none_or(|b| b.shown_places != places) {
                placed_otherwise.insert(path.as_path());
            }
            examples_moved |= left || before.map_or(0, |b| b.example_digest) != digest;
        }
        let same_modules = self.defining(&modules);
        // The examples and the sentinel tests of a file rest on facts another file decides: those
        // of callees, and which of the files defining one module defines a function.
        let mut resting: FxHashSet<PathBuf> = FxHashSet::default();
        if self.example_owners.is_some() || self.selection.is_enabled("MUT118") {
            let defined = (changed.iter()).filter_map(|func| self.index.file_of(func));
            resting.extend(defined.map(Path::to_path_buf));
            resting.extend(same_modules.iter().cloned());
        }
        for (path, _) in files {
            resting.remove(path);
        }
        examples_moved |= self.note_examples(&resting);
        // The reports of other files show places of these (call chains their call sites,
        // `MUT113` the container changes of their methods, `EFF112` where their sets take their
        // order): when they move, those diagnostics move with them.
        let mut affected = self.showing(&placed_otherwise);
        affected.extend(same_modules);
        // The help of a contract report names the allowed functions of every file.
        if examples_moved {
            affected.extend(self.example_reports.iter().cloned());
        }
        let patching =
            (files.iter()).map(|(path, found)| (path.as_path(), found.patches_builtins()));
        let trusting = self.note_builtins(patching);
        if self.selection.trusts_builtins() {
            affected.extend(trusting);
        }
        resting.extend(files.iter().map(|(path, _)| path.clone()));
        affected.extend(self.note_sentinel_tests(&resting));
        affected
    }

    /// Record what the help of contract reports can name of the files `paths` against the current
    /// index. Whether it differs.
    fn note_examples(&mut self, paths: &FxHashSet<PathBuf>) -> bool {
        let Some(owners) = &self.example_owners else {
            return false;
        };
        let mut moved = false;
        for path in paths {
            if let Some(held) = self.files.get_mut(path) {
                let digest = example_digest(owners, &self.index, path);
                moved |= std::mem::replace(&mut held.example_digest, digest) != digest;
            }
        }
        moved
    }

    /// What is known of the file at `path`, whose facts the index holds; `None` for one that is
    /// gone.
    fn known(&self, path: &Path, found: &Found) -> Option<FileMeta> {
        match found {
            Found::Text(text) => {
                let places = (self.index.files().get(path))
                    .map_or_else(no_places, |f| shown_places_digest(f, &text.source));
                let example_digest = (self.example_owners.as_ref())
                    .map_or(0, |owners| example_digest(owners, &self.index, path));
                Some(FileMeta {
                    module_name: text.module_name.clone(),
                    shown_places: Some(places),
                    example_digest,
                    text_digest: Some(text_digest(&text.source)),
                })
            }
            Found::Unread { module, .. } => Some(FileMeta {
                module_name: module.module_name.clone(),
                shown_places: Some(no_places()),
                example_digest: 0,
                text_digest: None,
            }),
            Found::Gone => None,
        }
    }

    /// Forget what the latest check of `path` found: no check of it follows.
    fn forget_check(&mut self, path: &Path) {
        self.shown.remove(path);
        self.example_reports.remove(path);
        self.withheld.remove(path);
        if let Some(kept) = &mut self.baseline_withheld {
            kept.remove(path);
        }
        self.check_reads.remove(path);
        self.check_failures.remove(path);
    }

    /// Re-analyze the `queued` files and, in turn, every file those re-analyses affect, until
    /// none is left. `source_of` reads a file (an open document's text, else the disk); a file
    /// it cannot read stays a module heki knows nothing about, and a file it finds gone leaves
    /// the project. Both give `None` in the result unless a decoding error has a report.
    /// Returns the latest outcome of every file re-analyzed or checked again.
    ///
    /// The files in the queue and those whose summaries read what their re-analyses changed are
    /// re-summarized, without judging the rules over the whole index or checking a file. The
    /// state is then judged once. The other files whose results may change
    /// ([`EditOutcome::rechecked`]) or whose reports from the judgment changed are read for
    /// checking. A lost source among them starts another round with the files it affects.
    /// Once all sources are accounted for, the files are checked side by side against the
    /// final state.
    ///
    /// It ends: re-analyzing a file whose inputs did not change since its last re-analysis
    /// changes nothing and affects no file, and each file's inputs change finitely often.
    pub fn refresh_all(
        &mut self,
        queued: impl IntoIterator<Item = PathBuf>,
        source_of: &dyn Fn(&Path) -> Source,
        texts: &RunTexts<'_>,
    ) -> BTreeMap<PathBuf, Option<EditOutcome>> {
        self.refresh_edited(queued, Vec::new(), source_of, texts)
    }

    /// [`Self::refresh_all`] after edits ([`Self::edit`]): `queued` are the files whose
    /// summaries read what the edits changed, `rechecked` the others whose checks only may
    /// change ([`EditOutcome::rechecked`]), which are checked again without being summarized
    /// again, as `heki check` does for a changed file.
    pub fn refresh_edited(
        &mut self,
        queued: impl IntoIterator<Item = PathBuf>,
        rechecked: impl IntoIterator<Item = PathBuf>,
        source_of: &dyn Fn(&Path) -> Source,
        texts: &RunTexts<'_>,
    ) -> BTreeMap<PathBuf, Option<EditOutcome>> {
        let mut queue: BTreeSet<PathBuf> = queued.into_iter().collect();
        let mut out: BTreeMap<PathBuf, Option<EditOutcome>> = BTreeMap::new();
        // The files to check again against the final state whose summaries stay.
        let mut rechecked: BTreeSet<PathBuf> = rechecked.into_iter().collect();
        // Every file re-analyzed or queued, which the limit bounds.
        let mut reached: FxHashSet<PathBuf> = queue.iter().cloned().collect();
        let files_limit = self.refresh_limit.map_or(usize::MAX, |l| l.files);
        // The text of every file re-analyzed, checked once no file is left.
        let mut unchecked: BTreeMap<PathBuf, String> = BTreeMap::new();
        // Keep the result of a failed read. Reading again can see another file. A file lost this
        // way is not queued again: no summary of it reads anything, and `out` holds it.
        let mut failed = BTreeMap::new();
        loop {
            if queue.is_empty() {
                rechecked.extend(self.judge_changes(&[], texts));
                rechecked.extend(self.note_import_reports(false));
                rechecked.extend(self.with_module_files(out.keys().chain(&rechecked)));
                self.judge_shared(&[], texts);
                for path in std::mem::take(&mut rechecked) {
                    if out.contains_key(&path) {
                        continue;
                    }
                    match source_of(&path) {
                        Source::Text(text) => {
                            out.insert(path.clone(), Some(EditOutcome::default()));
                            self.stale.remove(&path);
                            unchecked.insert(path, text);
                        }
                        source => {
                            // Removing the old summary can change other files' answers.
                            reached.insert(path.clone());
                            queue.insert(path.clone());
                            failed.insert(path, source);
                        }
                    }
                }
            }
            if queue.is_empty() {
                break;
            }
            if reached.len() > files_limit {
                self.refresh_exceeded = true;
                return out;
            }
            let sources: Vec<_> = (std::mem::take(&mut queue).into_iter())
                .map(|path| {
                    let source = failed.remove(&path).unwrap_or_else(|| source_of(&path));
                    (path, source)
                })
                .collect();
            let mut files = Vec::with_capacity(sources.len());
            for (path, found, outcome) in self.found(sources) {
                match &found {
                    Found::Text(text) => {
                        self.stats.dependent_reanalyses += 1;
                        unchecked.insert(path.clone(), text.source.clone());
                    }
                    _ => {
                        unchecked.remove(&path);
                    }
                }
                out.insert(path.clone(), outcome);
                files.push((path, found));
            }
            let (affected, _) = self.put(&files, true, texts);
            reached.extend(affected.reanalyzed.iter().cloned());
            queue.extend(affected.reanalyzed);
            rechecked.extend(affected.rechecked);
        }
        // A file checked again that does not parse (it stays a module heki knows nothing
        // about) has its syntax error for a report, as when a re-analysis finds it so.
        let this = &*self;
        let tables = this.shared_tables();
        let explainer = heki_effect::MustExplainer::new(&this.index);
        let mut groups: BTreeMap<&str, Vec<(PathBuf, String)>> = BTreeMap::new();
        for (path, text) in unchecked {
            let module = this.files[&path].module_name.as_str();
            groups.entry(module).or_default().push((path, text));
        }
        let check = |(_, group): (&str, Vec<(PathBuf, String)>)| {
            let mut files = Vec::new();
            let mut checked = Vec::new();
            for (path, text) in group {
                match this.parse(&path, &text) {
                    Ok(parsed) => files.push(parsed),
                    Err(e) => checked.push((path, Err(e))),
                }
            }
            let found = this.checked_together(&files, texts, (Some(&tables), Some(&explainer)));
            checked.extend(files.into_iter().zip(found).map(|(file, found)| {
                let functions = file.analysis.ir.functions.len();
                (file.path, Ok((found, functions)))
            }));
            checked
        };
        let checked: Vec<_> = groups.into_par_iter().flat_map_iter(check).collect();
        drop((explainer, tables));
        for (path, checked) in checked {
            let (diagnostics, withheld, functions) = match checked {
                Ok((checked, functions)) => {
                    let (diagnostics, withheld) = self.take_check(&path, checked);
                    (diagnostics, withheld, Some(functions))
                }
                Err(e) => (self.file_report(&e), Vec::new(), None),
            };
            let outcome = out.get_mut(&path).and_then(Option::as_mut);
            let outcome = outcome.expect("a file the round re-analyzed has an outcome");
            outcome.diagnostics = diagnostics;
            outcome.withheld = withheld;
            outcome.functions = functions;
        }
        out
    }

    /// What a round finds at the path of each file, from what reading it gave, with the file's
    /// outcome: the report of one that does not parse or is not text in its encoding, as for
    /// `heki check`, and no diagnostics yet for one that parses, which the round checks at its end.
    fn found(&self, sources: Vec<(PathBuf, Source)>) -> Vec<(PathBuf, Found, Option<EditOutcome>)> {
        let report = |error: &FileError| EditOutcome {
            diagnostics: self.file_report(error),
            ..EditOutcome::default()
        };
        (sources.into_par_iter().enumerate())
            .map(|(at, (path, source))| {
                let (found, outcome) = match source {
                    Source::Text(text) => match self.found_text(&path, text, at < KEPT_PARSED) {
                        Ok(text) => (Found::Text(Box::new(text)), Some(EditOutcome::default())),
                        Err(e) => (self.found_unread(&path, &e), Some(report(&e))),
                    },
                    Source::Unreadable(cause) => {
                        let error = FileError::unreadable(&path, &cause);
                        let reported = error.kind.is_report().then(|| report(&error));
                        (self.found_unread(&path, &error), reported)
                    }
                    Source::Gone => (Found::Gone, None),
                };
                (path, found, outcome)
            })
            .collect()
    }

    /// The text of the file at `path`, parsed when `keep`: the text the file's facts already come
    /// from is known to parse.
    fn found_text(&self, path: &Path, text: String, keep: bool) -> Result<FoundText, FileError> {
        if !keep && self.took(path, &text) {
            return Ok(FoundText {
                path: path.to_path_buf(),
                source: text,
                module_name: self.unread(path).module_name,
                patches_builtins: self.patching_builtins.contains(path),
                parsed: None,
            });
        }
        let mut found = FoundText::new(self.parse(path, &text)?);
        found.parsed.take_if(|_| !keep);
        Ok(found)
    }
}
