//! The reports a project had at the base of a `--since` diff.
//!
//! The base is analyzed in memory, from the tree git holds of it: the files that differ from it
//! leave the project, return to it or take the text they had. The disk gives the rest, with what
//! git does not track, and the settings, the rules and the contracts are those of the run.
//! Nothing is checked out. What git cannot tell of the base stops the analysis, and every report
//! of the run is shown.

use super::locked::{IgnoreFiles, untracked};
use super::{ResolvedSince, SinceRun, run_git};
use crate::check::add_file_reports;
use anyhow::{Context as _, Result, bail};
use heki_diagnostics::{
    BaselineKey, BaselineVersion, Diagnostic, RatchetBaseline, baseline_counts, path_text,
};
use heki_effect::code_kind::is_test_module;
use heki_effect::{ProjectDecls, ProjectTree, module_prefix};
use heki_env::TestFiles;
use heki_rules::matching_code_families;
use heki_rules::project::{Facts, Indexed, ProjectSources, is_suppression_report, own_path};
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, PoisonError};

/// The base of a diff, analyzed when its reports are first asked for.
#[derive(Debug)]
pub(super) struct Base {
    pub(super) repo_root: PathBuf,
    /// The commit or tree the diff is taken against.
    pub(super) oid: String,
    /// Whether the run reads its settings from the base ([`super::locked`]).
    pub(super) locked: bool,
    /// The ignore files of the base that a locked run reads, unless the disk has the same.
    pub(super) ignore_files: Option<IgnoreFiles>,
    /// The reports as a Ratchet baseline would record them, those a run shows and those with the
    /// heuristic ones it withholds, or why there are none.
    pub(super) reports: OnceCell<Result<[RatchetBaseline; 2], String>>,
    /// The renames ([`Self::renamed_files`]) the reports follow.
    pub(super) renamed: OnceCell<FxHashMap<String, String>>,
}

impl Base {
    pub(super) fn new(repo_root: PathBuf, oid: String) -> Self {
        Self {
            repo_root,
            oid,
            locked: false,
            ignore_files: None,
            reports: OnceCell::new(),
            renamed: OnceCell::new(),
        }
    }

    /// The reports of the base under the settings of the run.
    pub(super) fn reports(&self, run: SinceRun<'_>) -> Option<&[RatchetBaseline; 2]> {
        let reports = self.reports.get_or_init(|| {
            let reports = self.analyze(run, None);
            reports.map_err(|cause| format!("{cause:#}"))
        });
        reports.as_ref().ok()
    }

    /// The reports of the base. With `changed`, only the files that changed are analyzed, which
    /// gives the reports on their suppression comments and no other for certain.
    pub(super) fn analyze(
        &self,
        (project, selection, snapshot): SinceRun<'_>,
        changed: Option<&ResolvedSince>,
    ) -> Result<[RatchetBaseline; 2]> {
        let _phase = heki_ir::walk::phase("base");
        let tree = self.tree()?;
        let mut sources = ProjectSources::read_in(&tree, project)?;
        if let Some(unread) = sources.errors.iter().find(|e| !e.kind.is_report()) {
            bail!("git cannot read its `{}`", path_text(&unread.path));
        }
        sources.note_data_directories(selection, snapshot, &tree);
        // One that is no source of the analysis, such as a build script.
        if let Some(unread) = tree.unread() {
            let unread = unread.strip_prefix(&self.repo_root).unwrap_or(unread);
            bail!("git cannot read its `{}`", path_text(unread));
        }
        let renamed = self.renamed_files(&project.env.root)?;
        let renamed = self.renamed.get_or_init(|| renamed);
        if let Some(changed) = changed {
            let files = (project.files.iter()).filter(|f| changed.contains_file(&f.path));
            let files: BTreeSet<&String> = files.map(|f| &f.rel).collect();
            (sources.files).retain(|f| files.contains(renamed.get(&f.rel).unwrap_or(&f.rel)));
        }
        let (selection, snapshot) = (selection.clone(), snapshot.cloned());
        let indexed = Indexed::build(sources.parse()?, selection, snapshot, Facts::Check)?;
        let (mut diags, withheld) = indexed.diagnose()?;
        add_file_reports(&mut diags, &indexed.project.errors);
        let names = NamesNow::of(&indexed, project, renamed);
        let key_path = indexed.project.baseline_key();
        let recorded = |diags: &mut [Diagnostic]| {
            judge_all(diags, |_| false);
            let counts = baseline_counts(diags, &key_path, BaselineVersion::default());
            let counts = counts.into_iter();
            let counts = counts.filter_map(|(key, sites)| Some((names.key(key)?, sites)));
            let recorded = RatchetBaseline::from_counts(counts.collect(), BTreeMap::new());
            matching_code_families(recorded)
        };
        let shown = recorded(&mut diags);
        diags.extend(withheld);
        Ok([shown, recorded(&mut diags)])
    }

    /// `tree` as the ignore files of the run show it.
    pub(super) fn as_shown(&self, tree: ProjectTree) -> ProjectTree {
        match &self.ignore_files {
            Some(files) => files.shown(tree, &self.repo_root),
            None => tree,
        }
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
            let mut parts = entry.split([':', ' ']).skip(1);
            let mut part = || parts.next().unwrap_or_default();
            let (old, now, blob) = (part(), part(), part());
            let place = self.repo_root.join(path);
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
        let untracked = untracked(&self.repo_root, self.ignore_files.as_ref())?;
        let untracked = untracked.split_terminator('\0');
        gone.extend(untracked.map(|path| own_path(&self.repo_root.join(path))));
        let blobs = Blobs::of(&self.repo_root, &[])?;
        let contents = move |path: &Path| Some(blobs.read(texts.get(path)?));
        let top = &self.repo_root;
        let tree = ProjectTree::of_commit(top, gone, there, Box::new(contents));
        Ok(self.as_shown(tree))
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
const LINK: &str = "120000";
pub(super) const SUBMODULE: &str = "160000";

/// What the files of the base and their modules are called now: a file keeps its reports when it
/// moves, and so does code that names something in it. One that leaves the test code does not: a
/// report that is a warning there may be an error where the file is now.
struct NamesNow<'b> {
    /// The path of each renamed file by the one it had.
    renamed: &'b FxHashMap<String, String>,
    test_files: &'b TestFiles,
    /// The name of each module of the base the project still has, `None` where its files now
    /// define several.
    modules: FxHashMap<&'b str, Option<&'b str>>,
    base: &'b ProjectDecls,
}

impl<'b> NamesNow<'b> {
    fn of(
        indexed: &'b Indexed,
        project: &'b ProjectSources<()>,
        renamed: &'b FxHashMap<String, String>,
    ) -> Self {
        let now: FxHashMap<&str, &str> = (project.files.iter())
            .map(|file| (file.rel.as_str(), file.module_name.as_str()))
            .collect();
        let mut modules = FxHashMap::default();
        for file in &indexed.project.files {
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
            test_files: &project.env.cfg.test_files,
            modules,
            base: &indexed.decls,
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
        let in_tests = |rel: &str| is_test_module(rel, self.test_files);
        let moved = self.renamed.get(&key.path);
        if moved.is_some_and(|path| in_tests(&key.path) && !in_tests(path)) {
            return None;
        }
        Some(BaselineKey {
            target: now.join("|"),
            path: moved.cloned().unwrap_or(key.path),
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
                let module = module_prefix(name, |module| self.base.module(module).is_some());
                let now = module.and_then(|module| {
                    let of_module = name[module.len()..].strip_prefix('.');
                    let bound = of_module.and_then(|member| member.split('.').next());
                    let binds = |bound| self.base.module(module).is_some_and(|m| m.binds(bound));
                    (names_modules || bound.is_some_and(binds)).then_some(module)?;
                    let now = (*self.modules.get(module)?)?;
                    Some(format!("{now}{}", &part[module.len()..]))
                });
                now.unwrap_or_else(|| part.to_owned())
            })
            .collect()
    }
}

/// Let the comparison judge every report but the `new` ones, which no base holds: also one of a
/// contract that no recorded baseline may hold, and one on a suppression comment by its message,
/// which says how far the comment reaches.
pub(super) fn judge_all(diags: &mut [Diagnostic], new: impl Fn(&Diagnostic) -> bool) {
    for d in diags {
        d.baseline_never = new(d);
        if is_suppression_report(&d.rule_code) {
            d.key_target = Some(d.message.to_string());
        }
    }
}

/// The blobs of a repository, read one at a time by a `git cat-file --batch` that waits for the
/// next name.
pub(super) struct Blobs(Mutex<(Child, BufReader<ChildStdout>)>);

impl Blobs {
    pub(super) fn of(repo_root: &Path, options: &[&str]) -> Result<Self> {
        let mut git = Command::new("git")
            .args(["cat-file", "--batch"])
            .args(options)
            .current_dir(repo_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let answers = git.stdout.take().expect("stdout is piped");
        Ok(Self(Mutex::new((git, BufReader::new(answers)))))
    }

    /// The contents of `blob`.
    fn read(&self, blob: &str) -> std::io::Result<Vec<u8>> {
        Ok(self.entry(blob)?.1)
    }

    /// What git has for `name`, with its kind: `blob`, or `symlink` for a link that leaves the
    /// repository. git answers `<name> <kind> <size>` (`<kind> <size>` for a link), the contents
    /// and a line end, or `<name> missing` (also in a partial clone without its remote).
    pub(super) fn entry(&self, name: &str) -> std::io::Result<(String, Vec<u8>)> {
        let mut git = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (git, answers) = &mut *git;
        writeln!(git.stdin.as_mut().expect("stdin is piped"), "{name}")?;
        let mut header = String::new();
        answers.read_line(&mut header)?;
        let answer = header.trim_end().rsplit_once(' ');
        let answer = answer.and_then(|(of, size)| Some((of, size.parse::<usize>().ok()?)));
        let (of, size) = answer.ok_or(ErrorKind::NotFound)?;
        let mut contents = vec![0; size + 1];
        answers.read_exact(&mut contents)?;
        contents.truncate(size);
        let kind = of.rsplit(' ').next().unwrap_or(of);
        Ok((kind.to_owned(), contents))
    }
}
