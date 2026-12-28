//! The reports a project had at the base of a `--since` diff.
//!
//! The base is analyzed in memory, from the tree git holds of it: the files that differ from it
//! leave the project, return to it or take the text they had. The disk gives the rest, with what
//! git does not track. The contracts are those the base had, and the other settings and the rules
//! those of the run. Nothing is checked out. What git cannot tell of the base stops the analysis,
//! and every report of the run is shown. A run with a cache keeps what the analysis found
//! ([`super::kept`]).

use super::contracts::{self, Contracts, Which, by_contract};
use super::kept::{self, BoundNames, Found};
use super::locked::{AtCommit, IgnoreFiles, untracked};
use super::{ResolvedSince, SinceRun, run_git};
use crate::check::add_file_reports;
use anyhow::{Context as _, Result, bail};
use heki_diagnostics::{
    BaselineKey, Diagnostic, RatchetBaseline, ReportContract, Tally, path_text,
};
use heki_effect::code_kind::is_test_module;
use heki_effect::{ProjectTree, module_prefix};
use heki_env::{HekiConfig, TestFiles};
use heki_rules::matching_code_families;
use heki_rules::project::{ProjectSources, own_path};
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

/// The base of a diff, analyzed when its reports are first asked for.
#[derive(Debug)]
pub(super) struct Base {
    pub(super) repo_root: PathBuf,
    /// The commit or tree the diff is taken against.
    pub(super) oid: String,
    /// Those of the base, when a run asks for its settings and the disk has others.
    pub(super) ignore_files: Option<Rc<IgnoreFiles>>,
    commit: OnceCell<Arc<AtCommit>>,
    /// The configuration the base had, or why it cannot be read, when the change may edit it.
    pub(super) configuration: OnceCell<Result<HekiConfig, String>>,
    /// The entries of the Ratchet baseline the base had, when the run compares them.
    pub(super) recorded: OnceCell<BTreeMap<BaselineKey, Tally>>,
    /// What its analysis found, or why there is none.
    pub(super) reports: OnceCell<Result<BaseReports, String>>,
    /// Why its analysis failed, when only a count asked for it ([`Self::reports_to_count`]).
    not_counted: OnceCell<String>,
    /// The renames ([`Self::renamed_files`]) the reports follow.
    pub(super) renamed: OnceCell<FxHashMap<String, String>>,
}

/// The reports of each contract, and of none under `None`, as a Ratchet baseline would record them.
pub(super) type Reports = BTreeMap<Option<Which>, RatchetBaseline>;

/// What the analysis of the base finds, by the names its files, modules and contracts have now.
#[derive(Debug)]
pub(super) struct BaseReports {
    /// The reports a run shows.
    pub(super) shown: Reports,
    /// Those with the heuristic ones it withholds.
    pub(super) all: Reports,
    /// The tables of the run that the base had.
    pub(super) tables: BTreeSet<ReportContract>,
    /// The contracts of the run, as those reports name them.
    pub(super) contracts: Contracts,
    /// The entries of [`Base::recorded`].
    pub(super) recorded: BTreeMap<BaselineKey, Tally>,
}

impl Base {
    pub(super) fn new(repo_root: PathBuf, oid: String) -> Self {
        Self {
            repo_root,
            oid,
            ignore_files: None,
            commit: OnceCell::new(),
            configuration: OnceCell::new(),
            recorded: OnceCell::new(),
            reports: OnceCell::new(),
            not_counted: OnceCell::new(),
            renamed: OnceCell::new(),
        }
    }

    /// The files of the base: one reader for all that ask.
    pub(super) fn commit(&self) -> Result<&Arc<AtCommit>> {
        if self.commit.get().is_none() {
            let commit = Arc::new(AtCommit::of(&self.repo_root, &self.oid)?);
            _ = self.commit.set(commit);
        }
        Ok(self.commit.get().expect("just set"))
    }

    /// The reports of the base under its contracts and the other settings of the run.
    pub(super) fn reports(&self, run: SinceRun<'_>) -> Option<&BaseReports> {
        let reports = (self.reports).get_or_init(|| match self.not_counted.get() {
            Some(cause) => Err(cause.clone()),
            None => self.analyze_whole(run),
        });
        reports.as_ref().ok()
    }

    /// The same for the count of the withheld reports, analyzed when it `needs` them. A failure is
    /// remembered apart, as [`Self::reports`] has one where the run shows every report for it.
    pub(super) fn reports_to_count(&self, needs: bool, run: SinceRun<'_>) -> Option<&BaseReports> {
        if needs && self.reports.get().is_none() && self.not_counted.get().is_none() {
            match self.analyze_whole(run) {
                Ok(old) => _ = self.reports.set(Ok(old)),
                Err(cause) => _ = self.not_counted.set(cause),
            }
        }
        self.reports.get()?.as_ref().ok()
    }

    fn analyze_whole(&self, run: SinceRun<'_>) -> Result<BaseReports, String> {
        (self.analyze(run, None)).map_err(|cause| format!("{cause:#}"))
    }

    /// The reports of the base. With `changed`, only the files that changed are analyzed, which
    /// gives the reports on their suppression comments and no other for certain.
    pub(super) fn analyze(
        &self,
        run: SinceRun<'_>,
        changed: Option<&ResolvedSince>,
    ) -> Result<BaseReports> {
        let _phase = heki_ir::walk::phase("base");
        let project = run.project;
        let mut sources = self.sources(run)?;
        let renamed = self.renamed_files(&project.env.root)?;
        let renamed = self.renamed.get_or_init(|| renamed);
        if let Some(changed) = changed {
            let files = (project.files.iter()).filter(|f| changed.contains_file(&f.path));
            let files: BTreeSet<&String> = files.map(|f| &f.rel).collect();
            (sources.files).retain(|f| files.contains(renamed.get(&f.rel).unwrap_or(&f.rel)));
        }
        let (found, base) = if changed.is_some() {
            let (found, base, _) = kept::analyzed(run, sources)?;
            (found, base)
        } else {
            kept::found(run, sources)?
        };
        let Found {
            mut diags,
            withheld,
            names,
        } = found;
        add_file_reports(&mut diags, &base.errors);
        let names = NamesNow::of(&base, &names, project, renamed);
        let cfg = &base.env.cfg;
        let (then, now) = (contracts::named(cfg), contracts::named(&project.env.cfg));
        // A name heki derived from an entry follows the module in it when the change edits it.
        let pairs = contracts::paired(&then, &now, &|name| names.names_in(name, true));
        let [then, contracts] = contracts::compared(cfg, &project.env.cfg, &pairs);
        let key_path = base.baseline_key();
        let called_now = |counts: BTreeMap<BaselineKey, Tally>| {
            let counts = counts.into_iter();
            counts.filter_map(|(key, sites)| Some((names.key(key)?, sites)))
        };
        let recorded = |diags: &[Diagnostic]| {
            let (mut reports, none) = (Reports::new(), RatchetBaseline::default());
            let diags = diags.iter().enumerate();
            for (contract, found) in by_contract(&then, diags, |_| &none, &key_path) {
                let counts = called_now(found.0).collect();
                let of_it = RatchetBaseline::from_counts(counts, BTreeMap::new());
                reports.insert(contract, matching_code_families(of_it));
            }
            reports
        };
        let shown = recorded(&diags);
        diags.extend(withheld);
        Ok(BaseReports {
            shown,
            all: recorded(&diags),
            recorded: called_now(self.recorded.get().cloned().unwrap_or_default()).collect(),
            tables: pairs.into_values().collect(),
            contracts,
        })
    }

    /// The project of the run as the base has it, with its contracts.
    pub(super) fn sources(&self, run: SinceRun<'_>) -> Result<ProjectSources> {
        let tree = self.tree()?;
        let project = run.project;
        let mut cfg = project.env.cfg.as_written().clone();
        if let Some(of_base) = self.configuration.get() {
            cfg = contracts::with_contracts(cfg, of_base.as_ref().ok());
        }
        cfg.declared.clone_from(&project.env.cfg.declared);
        // What the files of the run tell, not those of the base.
        cfg.sources.modules_outside.clear();
        let mut sources = ProjectSources::read_in(&tree, project, cfg)?;
        if let Some(unread) = sources.errors.iter().find(|e| !e.kind.is_report()) {
            bail!("git cannot read its `{}`", path_text(&unread.path));
        }
        sources.note_data_directories(run.selection, run.snapshot, &tree);
        // One that is no source of the analysis, such as a build script.
        if let Some(unread) = tree.unread() {
            let unread = unread.strip_prefix(&self.repo_root).unwrap_or(unread);
            bail!("git cannot read its `{}`", path_text(unread));
        }
        Ok(sources)
    }

    /// The files of the base.
    fn tree(&self) -> Result<ProjectTree> {
        let (mut gone, mut there) = (BTreeSet::new(), BTreeSet::new());
        // The files whose text the disk does not have, with the blob git keeps of it: a link may
        // lead to one of any kind, and a build script or manifest tells what a build makes.
        let mut texts: FxHashMap<PathBuf, String> = FxHashMap::default();
        // Every file, whatever its kind: they decide which directories there are.
        let differing = self.differing("--no-renames --no-abbrev --ignore-submodules=none", &[])?;
        // `:<mode of the base> <mode now> <blob of the base> <blob now> <status>`, then the path.
        let mut fields = differing.split_terminator('\0');
        while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
            let place = self.repo_root.join(path);
            if is_empty_submodule(entry, &place) {
                continue;
            }
            let mut parts = entry.split([':', ' ']).skip(1);
            let mut part = || parts.next().unwrap_or_default();
            let (old, now, blob) = (part(), part(), part());
            let python = super::is_python_path(&place);
            if old == SUBMODULE {
                // Its texts are in a repository of its own: one the analysis needs ends it.
                let files = run_git(&place, &["ls-tree", "-r", "-z", "--name-only", blob])
                    .with_context(|| format!("the submodule `{path}` changed"))?;
                let files = files.split_terminator('\0').map(|file| place.join(file));
                there.extend(files.filter(|file| super::is_python_path(file)));
                gone.insert(place);
                continue;
            }
            if old == LINK && python {
                bail!("the symbolic link `{path}` changed");
            }
            let regular = |mode: &str| mode.starts_with("100");
            if regular(old) && regular(now) {
                texts.insert(own_path(&place), blob.to_owned());
                continue;
            }
            if now != ABSENT {
                gone.insert(own_path(&place));
            }
            if regular(old) {
                texts.insert(place.clone(), blob.to_owned());
                there.insert(place);
            }
        }
        let untracked = untracked(&self.repo_root, self.ignore_files.as_deref())?;
        gone.extend((untracked.iter()).map(|path| own_path(&self.repo_root.join(path))));
        let blobs = Blobs::of(&self.repo_root)?;
        let contents = move |path: &Path| Some(blobs.read(texts.get(path)?));
        let top = &self.repo_root;
        Ok(ProjectTree::of_commit(top, gone, there, Box::new(contents)))
    }

    /// The Python files below `root` that git takes for renamed since the base, as the diff of
    /// the run pairs them ([`super::collect`]): the path of each now by the one it had, relative
    /// to `root`.
    pub(super) fn renamed_files(&self, root: &Path) -> Result<FxHashMap<String, String>> {
        let renames = self.differing("--find-renames --diff-filter=R", &["*.py", "*.pyi"])?;
        let mut fields = renames.split_terminator('\0');
        let rel = |path: &str| {
            let place = self.repo_root.join(path);
            Some(path_text(place.strip_prefix(root).ok()?))
        };
        let mut renamed = FxHashMap::default();
        while let (Some(_), Some(old), Some(now)) = (fields.next(), fields.next(), fields.next()) {
            renamed.extend(rel(old).zip(rel(now)));
        }
        Ok(renamed)
    }

    /// What `git diff --raw` with `options` lists of `paths` (of every path without one): the
    /// files of the working tree that differ from the base.
    pub(super) fn differing(&self, options: &str, paths: &[&str]) -> Result<String> {
        let args = ["diff", "--raw", "-z", "--no-ext-diff"].into_iter();
        let args = args.chain(options.split(' ')).chain([&*self.oid, "--"]);
        let args: Vec<&str> = args.chain(paths.iter().copied()).collect();
        run_git(&self.repo_root, &args)
    }
}

/// The modes by which `git diff --raw` tells what is at a path.
const ABSENT: &str = "000000";
pub(super) const LINK: &str = "120000";
pub(super) const SUBMODULE: &str = "160000";

/// Whether `entry` of `git diff --raw` is a submodule of both sides that is not checked out at
/// `place`. Git leaves an empty directory there whatever commit it names, and none in a sparse
/// checkout without it, so the change moves no file of the project. One with files may have held
/// others at the base, and so may one whose directory is deleted, which has no mode now.
pub(super) fn is_empty_submodule(entry: &str, place: &Path) -> bool {
    let mut modes = entry.trim_start_matches(':').split(' ').take(2);
    modes.all(|mode| mode == SUBMODULE)
        && match place.read_dir() {
            Ok(mut files) => files.next().is_none(),
            Err(e) => e.kind() == ErrorKind::NotFound,
        }
}

/// What the files of the base and their modules are called now: a file keeps its reports when it
/// moves, and so does code that names something in it. One that leaves the test code does not: a
/// report that is a warning there may be an error where the file is now.
struct NamesNow<'b> {
    /// The path of each renamed file by the one it had.
    renamed: &'b FxHashMap<String, String>,
    /// Those of the base and those of the project.
    test_files: [&'b TestFiles; 2],
    /// The name of each module of the base the project still has, `None` where its files now
    /// define several.
    modules: FxHashMap<&'b str, Option<&'b str>>,
    base: &'b BoundNames,
}

impl<'b> NamesNow<'b> {
    fn of(
        base: &'b ProjectSources<()>,
        bound: &'b BoundNames,
        project: &'b ProjectSources<()>,
        renamed: &'b FxHashMap<String, String>,
    ) -> Self {
        let now: FxHashMap<&str, &str> = (project.files.iter())
            .map(|file| (file.rel.as_str(), file.module_name.as_str()))
            .collect();
        let mut modules = FxHashMap::default();
        for file in &base.files {
            let rel = renamed.get(&file.rel).unwrap_or(&file.rel);
            if let Some(&name) = now.get(rel.as_str()) {
                let known = modules
                    .entry(file.module_name.as_str())
                    .or_insert(Some(name));
                *known = known.filter(|known| *known == name);
            }
        }
        Self {
            renamed,
            test_files: [&base.env.cfg.test_files, &project.env.cfg.test_files],
            modules,
            base: bound,
        }
    }

    /// The key of a report of the base as the same report has it now, `None` when its file left
    /// the test code.
    fn key(&self, key: BaselineKey) -> Option<BaselineKey> {
        // The target of an import rule is a module or a name in one. Another rule names a
        // variable or a member as well, which may be spelled as a module is.
        let now = self.names_in(&key.target, key.rule_code.starts_with("IMP"));
        let mut now: Vec<&str> = now.split('|').collect();
        // The members a call may reach are listed in the order of their names.
        if key.target.split('|').is_sorted() {
            now.sort_unstable();
        }
        let [then_tests, now_tests] = self.test_files;
        let path = self.renamed.get(&key.path).unwrap_or(&key.path).clone();
        if is_test_module(&key.path, then_tests) && !is_test_module(&path, now_tests) {
            return None;
        }
        Some(BaselineKey {
            target: now.join("|"),
            path,
            ..key
        })
    }

    /// `text` with each dotted name in it that names a module of the base, or something the
    /// module binds, as it is called now. A name in quotes is a key or an argument, and one in
    /// backticks is part of a suppression comment: neither is code.
    fn names_in(&self, text: &str, names_modules: bool) -> String {
        let in_name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let parts = text.split_inclusive(|c| !in_name(c));
        let mut quoted: Option<char> = None;
        parts
            .map(|part| {
                let mark = part.chars().next_back().filter(|c| "\"'`".contains(*c));
                if let Some(open) = quoted {
                    quoted = quoted.filter(|_| mark != Some(open));
                    return part.to_owned();
                }
                quoted = mark;
                let name = part.trim_end_matches(|c| !in_name(c));
                let module = module_prefix(name, |module| self.base.is_module(module));
                let now = module.and_then(|module| {
                    let of_module = name[module.len()..].strip_prefix('.');
                    let bound = of_module.and_then(|member| member.split('.').next());
                    let binds = |bound| self.base.binds(module, bound);
                    (names_modules || bound.is_some_and(binds)).then_some(module)?;
                    let now = (*self.modules.get(module)?)?;
                    Some(format!("{now}{}", &part[module.len()..]))
                });
                now.unwrap_or_else(|| part.to_owned())
            })
            .collect()
    }
}

/// The blobs of a repository, read one at a time by a `git cat-file --batch` that waits for the
/// next name.
#[derive(Debug)]
pub(super) struct Blobs(Mutex<(Child, BufReader<ChildStdout>)>);

impl Blobs {
    pub(super) fn of(repo_root: &Path) -> Result<Self> {
        let mut git = Command::new("git")
            .args(["cat-file", "--batch"])
            .current_dir(repo_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let answers = git.stdout.take().expect("stdout is piped");
        Ok(Self(Mutex::new((git, BufReader::new(answers)))))
    }

    /// The contents of `blob`. git answers `<name> <kind> <size>`, the contents and a line end, or
    /// `<name> missing` (also in a partial clone without its remote).
    pub(super) fn read(&self, blob: &str) -> std::io::Result<Vec<u8>> {
        let mut git = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (git, answers) = &mut *git;
        writeln!(git.stdin.as_mut().expect("stdin is piped"), "{blob}")?;
        let mut header = String::new();
        answers.read_line(&mut header)?;
        let size = header.trim_end().rsplit(' ').next();
        let size: usize = (size.and_then(|size| size.parse().ok())).ok_or(ErrorKind::NotFound)?;
        let mut contents = vec![0; size + 1];
        answers.read_exact(&mut contents)?;
        contents.truncate(size);
        Ok(contents)
    }
}
