//! The source roots a project misses: the directories that, made source roots, resolve imports
//! that name no project module now, and the trial that says which of them may enter `src`.
//! `heki recommend` lists them with the trial's verdicts, and `heki check` says in one line how
//! many imports it does not follow for want of them ([`missed_line`]).

mod by_path;

use super::{MAX_EXAMPLES, MAX_LISTED, block};
use crate::DottedPattern;
use crate::contracts::{ConfiguredName, configured_names, first_name_change};
use crate::project::{
    FileError, ParsedFile, Project, ProjectEnv, display_path, module_of, parse_source, rel_posix,
};
use by_path::{ByPath, PROJECT_ROOT};
use heki_ast::LineIndex;
use heki_diagnostics::RatchetBaseline;
use heki_effect::{
    ModuleFound, ModuleLayout, ProjectDeclarations, ProjectDecls, ProjectTree, is_source_dir,
    is_stub, module_name_for_path, module_precedence, module_prefix,
};
use heki_env::HekiConfig;
use heki_semantic::{ModuleImport, StarImport};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::path::{Path, PathBuf};

/// The share of the project's own imports (one in a hundred) that those heki does not follow are
/// at least for `heki check` to say a line about them.
const MISSED_SHARE: usize = 100;

/// Whether `count` imports that heki does not follow, beside `followed` ones, are enough for a
/// line ([`MISSED_SHARE`]).
fn missed(count: usize, followed: usize) -> bool {
    count > 0 && count * MISSED_SHARE >= followed + count
}

/// Where a key goes in a project without heki settings, as the line says it.
const SETTINGS_PLACE: &str = " in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`";

/// The most directories the source-root trial tries, those resolving the most imports first.
pub const MAX_SOURCE_ROOT_TRIALS: usize = 8;

/// A directory that, made a source root, resolves imports that name no project module now.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SourceRoot {
    /// Relative to the project root.
    pub directory: String,
    /// The imports of its files that name no project module now.
    pub imports: usize,
    /// The first 50 of them.
    pub examples: Vec<ImportAt>,
    /// Whether the block adds it to `src`.
    pub in_block: bool,
    /// Why it is in the block or not.
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ImportAt {
    pub path: String,
    pub line: u32,
    /// The module or name the import names.
    pub name: String,
}

/// What the search reads of a project.
#[derive(Clone, Copy)]
pub struct Searched<'p> {
    pub env: &'p ProjectEnv,
    pub files: &'p [ParsedFile],
    /// The files heki cannot read or parse: only the modules they define count.
    pub errors: &'p [FileError],
    pub data_directories: &'p BTreeMap<String, ModuleFound>,
}

impl<'p> Searched<'p> {
    pub fn of(project: &'p Project) -> Self {
        Self {
            env: &project.env,
            files: &project.files,
            errors: &project.errors,
            data_directories: &project.data_directories,
        }
    }
}

/// The line of `heki check` on the imports it does not follow because the files they name are
/// below directories that are no source root, or are named by their path from the project root
/// ([`by_path`]): how many, the directories, and the `src` key the trial proposes, or why it
/// proposes none. `None` with `src` set, and when they are few ([`MISSED_SHARE`]): the trial does
/// not run then.
pub fn missed_line(
    project: Searched<'_>,
    decls: &ProjectDecls,
    baseline: Option<&RatchetBaseline>,
    shown: &dyn Fn(&Path) -> String,
) -> Option<String> {
    if project.env.cfg.src.is_some() {
        return None;
    }
    let missed = Missed::of(project, Some(&[]));
    let imports: usize = missed.ranked.iter().map(|(_, imports)| imports.len()).sum();
    // A project with settings has one file they are read from.
    let place = if project.env.cfg.configured {
        ""
    } else {
        SETTINGS_PLACE
    };
    let by_path = (missed.misses_by_path()).then(|| {
        let ByPath { named, roots, .. } = &missed.by_path;
        (named[0].clone(), format!("`{}`", roots.join("`, `")))
    });
    if by_path.is_none() && !self::missed(imports, missed.resolved_now.len()) {
        return None;
    }
    let roots = missed.tried(decls, baseline, shown);
    if let Some((named, below)) = by_path {
        let SourceRoot {
            imports,
            in_block,
            reason,
            ..
        } = &roots.candidates[0];
        let key = "`src = [\".\"]`";
        let end = match in_block {
            true => format!(": set {key}{place}"),
            false => format!(". `heki recommend` does not propose {key}: {reason}"),
        };
        return Some(format!(
            "{imports} import(s) name files below {below} by their path from the project root \
             (`{named}`), so heki did not follow them{end}"
        ));
    }
    let (proposed, refused): (Vec<&SourceRoot>, Vec<&SourceRoot>) =
        roots.candidates.iter().partition(|root| root.in_block);
    let told = if roots.src.is_some() {
        &proposed
    } else {
        &refused
    };
    let are = if told.len() == 1 {
        "is no source root"
    } else {
        "are no source roots"
    };
    let (imports, below) = imports_below(told);
    let mut line = format!(
        "{imports} import(s) name files below {below}, which {are}, so heki did not follow them"
    );
    if let Some(src) = &roots.src {
        line += &format!(": set `src = {}`{place}", block::array(src));
        if !refused.is_empty() {
            let (more, below) = imports_below(&refused);
            line += &format!(
                ". {more} more name files below {below}, which `heki recommend` keeps out of `src`"
            );
        }
    } else {
        let SourceRoot {
            directory, reason, ..
        } = refused[0];
        line += &format!(". `heki recommend` keeps `{directory}` out of `src`: {reason}");
    }
    Some(line)
}

/// How many imports name the files of `roots`, and the first of the directories.
fn imports_below(roots: &[&SourceRoot]) -> (usize, String) {
    let mut named: Vec<String> = (roots.iter().take(MAX_EXAMPLES))
        .map(|root| format!("`{}`", root.directory))
        .collect();
    if roots.len() > MAX_EXAMPLES {
        named.push("...".to_owned());
    }
    (
        roots.iter().map(|root| root.imports).sum(),
        named.join(", "),
    )
}

/// What the source-root trial found: each candidate directory, and the source roots the block
/// sets.
#[derive(Debug, Default)]
pub(super) struct SourceRoots {
    /// The first 50 candidates.
    pub candidates: Vec<SourceRoot>,
    /// How many there are.
    pub(super) total: usize,
    /// `src` as the block sets it: the source roots now, then the directories added.
    pub src: Option<Vec<String>>,
    /// The dotted paths of the project's files below the candidate directories that imports
    /// name (`config.env` of `backend/config/env.py`).
    below: FxHashSet<String>,
    /// The files `src` names otherwise than heki names them now.
    pub(super) renamed: Renamed,
}

impl SourceRoots {
    /// Whether the dotted name `name` is under a dotted path of a project file below a
    /// candidate directory.
    pub fn names_project_file(&self, name: &str) -> bool {
        !self.below.is_empty() && module_prefix(name, |p| self.below.contains(p)).is_some()
    }
}

/// The files a module layout names otherwise than the layout now, each with its module name now
/// and then, and the qualnames of what it defines ([`TreeFile::definitions`]).
#[derive(Debug, Default)]
pub(super) struct Renamed {
    pub(super) files: Vec<RenamedFile<String>>,
    /// Where each module name, now and then, is among the files.
    by_module: BTreeMap<String, Vec<usize>>,
}

impl Renamed {
    fn of(files: Vec<RenamedFile<String>>) -> Self {
        let mut by_module: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, f) in files.iter().enumerate() {
            for name in [&f.now, &f.then] {
                by_module.entry(name.clone()).or_default().push(i);
            }
        }
        Self { files, by_module }
    }

    /// The files `pattern`, read as Python imports it, may name a definition of now or then: a
    /// name it matches starts with its literal head, and so does the module's name, or it is a
    /// prefix of the head.
    fn may_name(&self, pattern: &DottedPattern) -> Vec<usize> {
        let head = literal_head(pattern);
        let below = (self
            .by_module
            .range::<str, _>((Bound::Included(head), Bound::Unbounded)))
        .take_while(|(module, _)| module.starts_with(head))
        .filter(|(module, _)| {
            head.is_empty() || matches!(module.as_bytes().get(head.len()), None | Some(b'.'))
        })
        .map(|(_, files)| files);
        let above = (head.match_indices('.')).filter_map(|(i, _)| self.by_module.get(&head[..i]));
        let mut files: Vec<usize> = below.chain(above).flatten().copied().collect();
        files.sort_unstable();
        files.dedup();
        files
    }

    /// Whether a name the contracts of `cfg` give definitions by would name a definition of one
    /// of the files otherwise ([`name_change`]): the contracts name it under the new layout, so
    /// they need it.
    /// The names are the full names `heki recommend` writes, read as Python imports them: a
    /// name written under the source roots does not name the module without them.
    pub(super) fn changes_names_of(
        &self,
        cfg: &HekiConfig,
        decls_now: &ProjectDecls,
        decls_then: &ProjectDecls,
    ) -> bool {
        configured_names(cfg).iter().any(|name| {
            // A selector table reads the declarations of any of the files.
            let files = match &name.selector {
                Some(_) => (0..self.files.len()).collect(),
                None => (name.patterns.iter())
                    .flat_map(|p| self.may_name(p))
                    .collect::<BTreeSet<usize>>(),
            };
            let rows: Vec<_> = (files.into_iter())
                .map(|i| &self.files[i])
                .map(|f| (f.now.as_str(), f.then.as_str(), f.definitions.as_slice()))
                .collect();
            first_name_change(
                std::slice::from_ref(name),
                &rows,
                (decls_now, Some(decls_then)),
                DottedPattern::names_as_imported,
            )
            .is_some()
        })
    }

    /// Whether the name of a file, now or then, is one of `pattern`, which names modules.
    pub(super) fn has_module_of(&self, pattern: &str) -> bool {
        let part = crate::NamePart::new(pattern, pattern, "import-boundaries.importers");
        let named = |name: &str| part.as_ref().is_ok_and(|part| part.is_match(name));
        // A group (`<project>`) names every module of the project.
        (self.files.iter()).any(|f| pattern.starts_with('<') || named(&f.now) || named(&f.then))
    }
}

/// The dotted names every full name `pattern` matches starts with: its module part, or its text
/// without one, up to the first name with a character of the glob syntax.
fn literal_head(pattern: &DottedPattern) -> &str {
    let text = pattern.module().unwrap_or(pattern.name()).text();
    match text.find(crate::GLOB_CHARACTERS) {
        Some(glob) => text[..glob].rfind('.').map_or("", |dot| &text[..dot]),
        None => text,
    }
}

/// A file a module layout names otherwise: its module name now and then, and the qualnames of
/// what it defines.
#[derive(Debug)]
pub(super) struct RenamedFile<S> {
    now: S,
    pub(super) then: S,
    definitions: Vec<S>,
}

/// The files of `tree` that `prev` and `next` name apart, each with its name under `now` and
/// under `next`.
fn renamed_files<'n>(
    tree: &'n [TreeFile<'_>],
    now: &'n Names,
    prev: &Names,
    next: &'n Names,
) -> Vec<RenamedFile<&'n str>> {
    (tree.iter().enumerate())
        .filter(|&(i, _)| prev.files[i].0 != next.files[i].0)
        .map(|(i, f)| RenamedFile {
            now: now.files[i].0.as_str(),
            then: next.files[i].0.as_str(),
            definitions: f.definitions(),
        })
        .collect()
}

/// A Python file below the project root, as the source-root trial reads it.
struct TreeFile<'p> {
    path: Cow<'p, Path>,
    /// Relative to the project root, POSIX.
    rel: Cow<'p, str>,
    read: Read<'p>,
}

enum Read<'p> {
    Analyzed(&'p ParsedFile),
    /// A file the paths given leave out, as [`Surroundings`](super::Surroundings) read it.
    LeftOut(&'p LeftOutFacts),
    /// A file heki cannot read or parse: only the module it defines counts.
    Unread,
}

impl TreeFile<'_> {
    fn imports(&self) -> &[ModuleImport] {
        match &self.read {
            Read::Analyzed(f) => &f.semantic.imports,
            Read::LeftOut(facts) => &facts.imports,
            Read::Unread => &[],
        }
    }

    /// The `from m import *` statements, which [`Self::imports`] leaves out.
    fn star_imports(&self) -> &[StarImport] {
        match &self.read {
            Read::Analyzed(f) => &f.semantic.star_imports,
            Read::LeftOut(facts) => &facts.star_imports,
            Read::Unread => &[],
        }
    }

    /// The qualnames of its functions (its body, `<module>`, included) and classes.
    fn definitions(&self) -> Vec<&str> {
        match &self.read {
            Read::Analyzed(f) => file_definitions(f).collect(),
            Read::LeftOut(facts) => facts.names.iter().map(String::as_str).collect(),
            Read::Unread => Vec::new(),
        }
    }
}

/// What the advice uses of a file the paths given leave out: its imports, and the qualnames of
/// its definitions.
#[derive(Debug)]
pub struct LeftOutFacts {
    pub(super) path: PathBuf,
    pub(super) rel: String,
    pub(super) source: String,
    imports: Vec<ModuleImport>,
    star_imports: Vec<StarImport>,
    names: Vec<String>,
}

/// A file the paths given leave out, read once: `None` when heki cannot read or parse it.
#[derive(Debug)]
pub struct LeftOutFile {
    path: PathBuf,
    pub(super) read: Option<LeftOutFacts>,
}

impl LeftOutFile {
    pub(super) fn read<T, C>(project: &Project<T, C>, path: PathBuf) -> Self {
        let env = &project.env;
        let read = heki_ast::read_source(&path).ok().and_then(|source| {
            let f = parse_source(
                &path,
                &env.root,
                source.clone(),
                &env.layout,
                env.runtime,
                &env.cfg.test_files,
            )
            .ok()?;
            Some(LeftOutFacts {
                names: file_definitions(&f).map(str::to_owned).collect(),
                imports: f.analysis.semantic.imports,
                star_imports: f.analysis.semantic.star_imports,
                path: f.path,
                rel: f.rel,
                source,
            })
        });
        Self { path, read }
    }
}

/// The Python files below the project root that `heki check` on the root reads: those analyzed,
/// in the order of `Project::files` (so that an index of one is its index there), those
/// `left_out` holds, then those heki cannot read or parse.
fn python_files<'p>(project: Searched<'p>, left_out: &'p [LeftOutFile]) -> Vec<TreeFile<'p>> {
    let env = &project.env;
    let mut tree: Vec<TreeFile<'p>> = (project.files.iter())
        .map(|f| TreeFile {
            path: Cow::Borrowed(&f.path),
            rel: Cow::Borrowed(&f.rel),
            read: Read::Analyzed(f),
        })
        .collect();
    let mut unread: Vec<TreeFile<'p>> = (project.errors.iter())
        .map(|e| TreeFile {
            path: Cow::Borrowed(&e.path),
            rel: Cow::Owned(rel_posix(&e.path, &env.root)),
            read: Read::Unread,
        })
        .collect();
    for file in left_out {
        match &file.read {
            Some(facts) => tree.push(TreeFile {
                path: Cow::Borrowed(&facts.path),
                rel: Cow::Borrowed(&facts.rel),
                read: Read::LeftOut(facts),
            }),
            None => unread.push(TreeFile {
                path: Cow::Owned(display_path(&file.path)),
                rel: Cow::Owned(rel_posix(&file.path, &env.root)),
                read: Read::Unread,
            }),
        }
    }
    tree.extend(unread);
    tree
}

/// The module names of the files of a tree under one module layout, as heki's index gives them.
struct Names {
    /// Of each file: its module and whether it is a package.
    files: Vec<(String, bool)>,
    /// Of each module name, the file heki's index takes it from ([`module_precedence`]).
    owners: FxHashMap<String, usize>,
    /// The files of one kind (implementations or stubs) that define one module, of each module
    /// more than one such file defines.
    shared: BTreeSet<Vec<usize>>,
    layout: ModuleLayout,
}

impl Names {
    fn under(tree: &[TreeFile<'_>], layout: &ModuleLayout) -> Self {
        let files: Vec<(String, bool)> = (tree.iter())
            .map(|f| module_of(&f.rel, &f.path, layout))
            .collect();
        let mut owners: FxHashMap<String, usize> = FxHashMap::default();
        let mut kinds: FxHashMap<(&str, bool), Vec<usize>> = FxHashMap::default();
        for (i, (module, _)) in files.iter().enumerate() {
            let path: &Path = &tree[i].path;
            owners
                .entry(module.clone())
                .and_modify(|o| {
                    if module_precedence(path) > module_precedence(&tree[*o].path) {
                        *o = i;
                    }
                })
                .or_insert(i);
            kinds
                .entry((module.as_str(), is_stub(path)))
                .or_default()
                .push(i);
        }
        let shared = kinds.into_values().filter(|f| f.len() > 1).collect();
        Self {
            files,
            owners,
            shared,
            layout: layout.clone(),
        }
    }

    /// The source root holding file `i`, `None` for the project root.
    fn root_of(&self, tree: &[TreeFile<'_>], i: usize) -> Option<&str> {
        self.layout.source_root_of(Path::new(tree[i].rel.as_ref()))
    }

    /// What the dotted name `name` names under this layout: the file heki's index resolves it
    /// into (the longest module it is or is below, [`module_prefix`]), and the rest of the name,
    /// which names something in that module (`.load` of `config.env.load`). Two layouts that
    /// give a name the same target let heki follow it to the same definition.
    fn target<'n>(&self, name: &'n str) -> Option<Target<'n>> {
        let module = module_prefix(name, |p| self.owners.contains_key(p))?;
        Some(Target {
            file: self.owners[module],
            rest: &name[module.len()..],
        })
    }

    /// The dotted name the import `imp` of file `i` names: the module of `import a.b`, the
    /// name `from` imports below its module, the module of a relative import resolved from the
    /// file's own (`None` when it climbs past the top).
    fn imported(&self, i: usize, imp: &ModuleImport) -> Option<String> {
        let (module, is_package) = &self.files[i];
        heki_semantic::imported_name(
            module,
            *is_package,
            imp,
            self.layout.root_package.as_deref(),
        )
    }

    /// The module the star import `star` of file `i` takes the names of.
    fn star_imported(&self, i: usize, star: &StarImport) -> Option<String> {
        let (module, is_package) = &self.files[i];
        heki_semantic::loaded_module(
            module,
            *is_package,
            star.level,
            star.module.as_deref(),
            self.layout.root_package.as_deref(),
        )
    }
}

/// What a dotted name names under a module layout ([`Names::target`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target<'n> {
    file: usize,
    rest: &'n str,
}

impl Target<'_> {
    /// As a refusal says it: the file, and the name in it when the target is not the module.
    fn describe(t: Option<Self>, tree: &[TreeFile<'_>], shown: &dyn Fn(&Path) -> String) -> String {
        let Some(t) = t else {
            return "no project module".to_owned();
        };
        let path = shown(&tree[t.file].path);
        match t.rest.strip_prefix('.') {
            Some(rest) => format!("`{rest}` of {path}"),
            None => path,
        }
    }
}

/// Directory names that hold sample files a test reads (`tests/data/expected`), whose own
/// layout is no source root of the project.
const FIXTURE_DATA_DIRS: [&str; 4] = ["data", "fixtures", "testdata", "test_data"];

/// Whether a directory (a path below the project root with `/`) is, or is inside, a folder of
/// fixture data.
fn holds_fixture_data(dir: &str) -> bool {
    dir.split('/').any(|part| FIXTURE_DATA_DIRS.contains(&part))
}

/// One import of a file that names no project module now.
struct Unresolved {
    file: usize,
    /// Its index among the file's imports.
    import: usize,
    name: String,
}

/// The imports of a project the search looked at.
pub(super) struct Missed<'p> {
    project: Searched<'p>,
    /// The files the paths given leave out, `None` when there are more than heki reads.
    left_out: Option<&'p [LeftOutFile]>,
    /// Every Python file below the project root, and its module name now.
    tree: Vec<TreeFile<'p>>,
    current: Names,
    /// The candidate directories with the imports that name their files and no project module
    /// now, the most imports first.
    ranked: Vec<(String, Vec<Unresolved>)>,
    /// The imports that name a project module now, by file, then index among its imports.
    resolved_now: Vec<(usize, usize)>,
    /// The imports of files below a source root by their path from the project root.
    by_path: ByPath,
    /// [`SourceRoots::below`].
    below: FxHashSet<String>,
}

impl<'p> Missed<'p> {
    pub(super) fn of(project: Searched<'p>, left_out: Option<&'p [LeftOutFile]>) -> Self {
        let (env, disk) = (project.env, &ProjectTree::default());
        let tree = python_files(project, left_out.unwrap_or_default());
        let current = Names::under(&tree, &env.layout);
        let roots = &env.layout.source_roots;
        // The directories below which a dotted path is a file of the project: each pair once, and
        // per dotted path how many directories and the first. A regular package is no source root
        // (as one, its `__init__.py` would be a module named `__init__`), as heki's detection
        // decides.
        let mut source_dirs: FxHashMap<String, bool> = FxHashMap::default();
        let mut pairs: FxHashSet<(String, String)> = FxHashSet::default();
        let mut below: FxHashMap<String, (usize, String)> = FxHashMap::default();
        for f in project.files {
            let parts: Vec<&str> = f.rel.split('/').collect();
            for i in 1..parts.len() {
                let dir = parts[..i].join("/");
                let is_source_dir = !roots.contains(&dir)
                    && !holds_fixture_data(&dir)
                    && *source_dirs
                        .entry(dir.clone())
                        .or_insert_with(|| is_source_dir(&env.root.join(&dir), disk));
                let dotted = is_source_dir
                    .then(|| module_name_for_path(Path::new(&parts[i..].join("/"))))
                    .flatten();
                if let Some((dotted, _)) = dotted
                    && pairs.insert((dotted.clone(), dir.clone()))
                {
                    below.entry(dotted).or_insert((0, dir)).0 += 1;
                }
            }
        }
        let mut named_below: FxHashSet<String> = FxHashSet::default();
        let mut by_dir: BTreeMap<String, Vec<Unresolved>> = BTreeMap::new();
        let mut resolved_now: Vec<(usize, usize)> = Vec::new();
        let mut by_path = ByPath::of(project);
        for (i, f) in tree.iter().enumerate() {
            for (k, imp) in f.imports().iter().enumerate() {
                let Some(name) = current.imported(i, imp) else {
                    continue;
                };
                if current.target(&name).is_some() {
                    resolved_now.push((i, k));
                    continue;
                }
                let top = name.split('.').next().unwrap_or(&name);
                // Only the files analyzed make candidates; the others are checked.
                if !matches!(f.read, Read::Analyzed(_))
                    || imp.level > 0
                    || heki_env::is_stdlib_module(top)
                    || env.kb.is_opaque_to_layer3(top)
                {
                    continue;
                }
                let unresolved = |name| Unresolved {
                    file: i,
                    import: k,
                    name,
                };
                let Some(dotted) = module_prefix(&name, |p| below.contains_key(p)) else {
                    by_path.offer(unresolved(name));
                    continue;
                };
                let (count, first) = &below[dotted];
                named_below.insert(dotted.to_owned());
                // Below several directories, the import is of the one holding the importing file
                // (its own application's), the deepest; one that holds none is no candidate's.
                let dir = if *count == 1 {
                    Some(first.clone())
                } else {
                    let parts: Vec<&str> = f.rel.split('/').collect();
                    (1..parts.len())
                        .rev()
                        .map(|n| parts[..n].join("/"))
                        .find(|dir| pairs.contains(&(dotted.to_owned(), dir.clone())))
                };
                if let Some(dir) = dir {
                    let imports = by_dir.entry(dir).or_default();
                    imports.push(unresolved(name.clone()));
                }
            }
        }
        let mut ranked: Vec<(String, Vec<Unresolved>)> = by_dir.into_iter().collect();
        ranked.sort_by(|a, b| {
            (std::cmp::Reverse(a.1.len()), &a.0).cmp(&(std::cmp::Reverse(b.1.len()), &b.0))
        });
        Self {
            project,
            left_out,
            tree,
            current,
            ranked,
            resolved_now,
            by_path,
            below: named_below,
        }
    }

    /// The source-root trial (no analysis: it computes the module names `heki check` would give the
    /// files with `src` set, and resolves the imports by them as heki's index does). A candidate is
    /// a directory below the project root, neither a source root nor a regular package, below which
    /// the dotted path of an import that names no project module now is a file
    /// (`backend/config/env.py` for `import config.env`). An import of the standard library or of a
    /// package the catalog covers is no candidate's, and neither is one whose path is below several
    /// directories none of which holds the importing file. The candidates resolving the most imports
    /// are tried first, each with the ones already taken, over every Python file below the project
    /// root (those [`Self::left_out`] holds, the files the paths given leave out, included; when it is
    /// `None`, there are more than heki reads, and none is tried): one enters the block when its
    /// imports resolve into its own files, no two files of one kind define one module that did not
    /// before, every import that resolves now and every import of a candidate taken still names the
    /// same module of the same file, and the configuration's contracts and `baseline`'s entries name
    /// what they name now, by the matchers the rules use. The block is then judged whole: a
    /// candidate under which an import no candidate taken was taken for would name a file below
    /// another root than the importing file's stays out, and the others are tried again. Where the
    /// project misses its imports by path ([`Self::misses_by_path`]), the project root is tried
    /// before them, as the only source root.
    pub(super) fn tried(
        mut self,
        decls: &ProjectDecls,
        baseline: Option<&RatchetBaseline>,
        shown: &dyn Fn(&Path) -> String,
    ) -> SourceRoots {
        let mut out = SourceRoots {
            total: self.ranked.len(),
            below: std::mem::take(&mut self.below),
            ..SourceRoots::default()
        };
        let by_path = self.misses_by_path();
        if by_path {
            out.total += 1;
            out.below.extend(std::mem::take(&mut self.by_path.named));
        }
        self.ranked.truncate(MAX_LISTED);
        let (tree, current, ranked) = (&self.tree, &self.current, &self.ranked);
        let trial = SourceRootTrial {
            missed: &self,
            decls,
            configured: &configured_names(&self.project.env.cfg),
            baseline,
            shown,
        };
        // The block, judged whole: a candidate taken that makes an import no candidate taken was
        // taken for resolve into a file below another root than the importing file's is left out,
        // and the others are tried again without it.
        let unverifiable = self.left_out.is_none();
        let root = by_path.then(|| match unverifiable {
            true => Err(Block::unverifiable_reason()),
            false => trial.attempt(
                current,
                &[PROJECT_ROOT.to_owned()],
                &self.by_path.imports,
                &self.resolved_now,
            ),
        });
        let refused = root.as_ref().map(|root| root.as_ref().err().cloned());
        let block = if let Some(Ok(names)) = root {
            Block::of_project_root(names, ranked.len())
        } else if unverifiable {
            Block::unverifiable(ranked.len())
        } else {
            let mut kept_out: BTreeMap<usize, String> = BTreeMap::new();
            loop {
                let block = trial.take(&kept_out);
                match block.by_chance(&trial) {
                    Some((n, reason)) => {
                        kept_out.insert(n, reason);
                    }
                    None => break block,
                }
            }
        };
        let examples = |imports: &[Unresolved]| -> Vec<ImportAt> {
            (imports.iter().take(MAX_LISTED))
                .map(|u| ImportAt {
                    path: shown(&tree[u.file].path),
                    line: LineIndex::from_source(&self.project.files[u.file].source)
                        .line(self.tree[u.file].imports()[u.import].span.start),
                    name: u.name.clone(),
                })
                .collect()
        };
        if let Some(refused) = refused {
            let examples = examples(&self.by_path.imports);
            let root = self.project_root(examples, refused.as_ref());
            out.candidates.push(root);
        }
        for (n, (dir, imports)) in ranked.iter().enumerate() {
            let verdict = block.verdicts.get(n).cloned().unwrap_or_else(|| {
                Some(format!(
                    "not tried: only the first {MAX_SOURCE_ROOT_TRIALS} directories by imports are"
                ))
            });
            out.candidates.push(SourceRoot {
                directory: dir.clone(),
                imports: imports.len(),
                examples: examples(imports),
                in_block: verdict.is_none(),
                reason: verdict.unwrap_or_else(|| {
                    "its imports resolve, and no import, contract, or baseline entry loses its \
                 module"
                        .to_owned()
                }),
            });
        }
        out.candidates.truncate(MAX_LISTED);
        if let Some(names) = &block.names {
            let renamed = renamed_files(tree, current, current, names).into_iter();
            out.renamed = Renamed::of(
                renamed
                    .map(|f| RenamedFile {
                        now: f.now.to_owned(),
                        then: f.then.to_owned(),
                        definitions: f.definitions.into_iter().map(str::to_owned).collect(),
                    })
                    .collect(),
            );
        }
        out.src = block.src;
        out
    }
}

/// What the source-root trial reads: the project and every Python file below its root, their
/// module names now, the candidates by rank with their imports, the imports that resolve now,
/// and the names the configuration and the baseline use.
struct SourceRootTrial<'t> {
    missed: &'t Missed<'t>,
    decls: &'t ProjectDecls,
    configured: &'t [ConfiguredName<'t>],
    baseline: Option<&'t RatchetBaseline>,
    shown: &'t dyn Fn(&Path) -> String,
}

/// The candidates one pass of the trial takes.
struct Block {
    /// Of each candidate tried, by rank: `None` when taken, else why not.
    verdicts: Vec<Option<String>>,
    /// `src` with the candidates taken, `None` when none is.
    src: Option<Vec<String>>,
    /// The module names with the candidates taken, `None` when none is.
    names: Option<Names>,
    /// The imports the block leaves naming what they name: those that resolve now, then those
    /// of each candidate taken (by file, then index among its imports).
    kept: FxHashSet<(usize, usize)>,
}

impl SourceRootTrial<'_> {
    /// The first [`MAX_SOURCE_ROOT_TRIALS`] candidates tried in rank order, each with the ones
    /// already taken, but for those `kept_out` gives a reason for.
    fn take(&self, kept_out: &BTreeMap<usize, String>) -> Block {
        let roots = &self.missed.project.env.layout.source_roots;
        let mut kept: Vec<(usize, usize)> = self.missed.resolved_now.to_vec();
        let mut block = Block {
            verdicts: Vec::new(),
            src: None,
            names: None,
            kept: FxHashSet::default(),
        };
        let mut accepted: Vec<&str> = Vec::new();
        for (n, (dir, imports)) in self.missed.ranked.iter().enumerate() {
            if n >= MAX_SOURCE_ROOT_TRIALS {
                break;
            }
            if let Some(reason) = kept_out.get(&n) {
                block.verdicts.push(Some(reason.clone()));
                continue;
            }
            let mut with: Vec<String> = roots.clone();
            with.extend(accepted.iter().map(|d| (*d).to_owned()));
            with.push(dir.clone());
            let prev = block.names.as_ref().unwrap_or(&self.missed.current);
            let reason = match self.attempt(prev, &with, imports, &kept) {
                Ok(next) => {
                    accepted.push(dir);
                    block.src = Some(with);
                    kept.extend(imports.iter().map(|u| (u.file, u.import)));
                    block.names = Some(next);
                    None
                }
                Err(reason) => Some(reason),
            };
            block.verdicts.push(reason);
        }
        block.kept = kept.into_iter().collect();
        block
    }

    /// The module names with the source roots `src`, the last of which is tried for `imports`, or
    /// why it stays out of the block. `prev` are the names without it, under which each import of
    /// `kept` names what it must keep naming.
    fn attempt(
        &self,
        prev: &Names,
        src: &[String],
        imports: &[Unresolved],
        kept: &[(usize, usize)],
    ) -> Result<Names, String> {
        let mut source_roots = Vec::new();
        for directory in src {
            let root = heki_env::source_root(directory);
            source_roots
                .push(root.map_err(|_| format!("`src` would read `{directory}` as a glob"))?);
        }
        let env = self.missed.project.env;
        // A configured `src` replaces the detection, the workspace members' packages included:
        // the layout names those files below its roots, and the imports resolved now that it
        // would change keep the directory out.
        let configured = HekiConfig {
            src: Some(source_roots),
            ..env.cfg.clone()
        };
        let layout = ModuleLayout::detect(&env.root, &configured);
        let next = Names::under(&self.missed.tree, &layout);
        let dir = src.last().map_or(PROJECT_ROOT, String::as_str);
        match self.refusal(prev, &next, dir, imports, kept) {
            Some(reason) => Err(reason),
            None => Ok(next),
        }
    }

    /// Why the layout of `next` stays out of the block, or `None` when it may enter it
    /// ([`Self::attempt`]).
    fn refusal(
        &self,
        prev: &Names,
        next: &Names,
        dir: &str,
        imports: &[Unresolved],
        kept: &[(usize, usize)],
    ) -> Option<String> {
        let (tree, shown) = (&self.missed.tree, self.shown);
        // Each import the directory is tried for names one of its files, the one whose path
        // below it the import spells.
        for u in imports {
            let Some(t) = next.target(&u.name) else {
                return Some(format!("`{}` would still name no project module", u.name));
            };
            if next.root_of(tree, t.file).unwrap_or(PROJECT_ROOT) != dir {
                return Some(format!(
                    "`{}` in {} would name {}, not a file below `{dir}`",
                    u.name,
                    shown(&tree[u.file].path),
                    Target::describe(Some(t), tree, shown)
                ));
            }
        }
        // heki takes a module from one file (an implementation before its stub): files of one
        // kind sharing a name leave the others' definitions out.
        if let Some(files) = (next.shared.iter()).find(|f| !self.missed.current.shared.contains(*f))
        {
            let mut paths: Vec<String> = files.iter().map(|&i| shown(&tree[i].path)).collect();
            let last = paths.pop().unwrap_or_default();
            return Some(format!(
                "{} and {last} would each define module `{}`",
                paths.join(", "),
                next.files[files[0]].0
            ));
        }
        // The block as a whole keeps what an import that resolves now names, and what the imports
        // a candidate was taken for name: a later, deeper source root may rename those files. A
        // prefix still being a module is not enough (`backend` of `backend.lib.config.env` once
        // `backend/lib` is a source root): heki would follow the name into another file.
        let moved = |i: usize, named: &dyn Fn(&Names) -> Option<String>| {
            let (name, renamed) = (named(prev)?, named(next));
            let was = prev.target(&name)?;
            let now = renamed.as_deref().and_then(|n| next.target(n));
            (now != Some(was)).then(|| {
                format!(
                    "`{name}` in {} would name {}, not {}",
                    shown(&tree[i].path),
                    Target::describe(now, tree, shown),
                    Target::describe(Some(was), tree, shown)
                )
            })
        };
        (kept.iter())
            .find_map(|&(i, k)| moved(i, &|names| names.imported(i, &tree[i].imports()[k])))
            .or_else(|| {
                (tree.iter().enumerate()).find_map(|(i, f)| {
                    (f.star_imports().iter())
                        .find_map(|star| moved(i, &|names| names.star_imported(i, star)))
                })
            })
            .or_else(|| self.contract_change(prev, next))
            .or_else(|| self.baseline_change(next))
    }

    fn contract_change(&self, prev: &Names, next: &Names) -> Option<String> {
        let uses_decls =
            !self.configured.is_empty() && crate::contracts::uses_declarations(self.configured);
        let picked = (0..self.missed.tree.len())
            .filter(|&i| uses_decls || prev.files[i].0 != next.files[i].0);
        let defs: Vec<_> = picked
            .clone()
            .map(|i| self.missed.tree[i].definitions())
            .collect();
        let rows: Vec<_> = picked
            .zip(&defs)
            .map(|(i, d)| (&*self.missed.current.files[i].0, &*next.files[i].0, &d[..]))
            .collect();
        let ctx = uses_decls.then_some((
            self.missed.project,
            self.missed.left_out.unwrap_or_default(),
            &next.layout,
        ));
        contract_change_text(self.configured, &rows, self.decls, ctx)
    }

    /// The first dotted name in an entry of the baseline that names a module `next` names
    /// otherwise: heki would write the key of the report with the new name, which the entry
    /// would not match.
    fn baseline_change(&self, next: &Names) -> Option<String> {
        let current = &self.missed.current;
        let dotted = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        (self.baseline?.counts.keys())
            .flat_map(|key| [&key.target, &key.qualname])
            .flat_map(|text| text.split(|c| !dotted(c)).map(|run| run.trim_matches('.')))
            .find_map(|run| {
                let t = current.target(run)?;
                let renamed = &next.files[t.file].0;
                (*renamed != current.files[t.file].0).then(|| {
                    format!(
                        "the baseline names `{run}`, which heki would write `{renamed}{}`",
                        t.rest
                    )
                })
            })
    }
}

impl Block {
    /// The verdicts when the paths given leave out Python files heki does not read: no
    /// candidate is tried, as heki cannot check what the block changes for them.
    fn unverifiable(candidates: usize) -> Self {
        let reason = Self::unverifiable_reason();
        Self {
            verdicts: vec![Some(reason); candidates.min(MAX_SOURCE_ROOT_TRIALS)],
            src: None,
            names: None,
            kept: FxHashSet::default(),
        }
    }

    fn unverifiable_reason() -> String {
        format!(
            "not tried: the paths given leave out more Python files below the project root \
             than heki reads ({MAX_LISTED}), and a source root may change what those import"
        )
    }

    /// The project root as the only source root, which gives the files `names`: none of the
    /// `candidates` is one beside it.
    fn of_project_root(names: Names, candidates: usize) -> Self {
        let reason = "not tried: the project root is the only source root of the block";
        Self {
            verdicts: vec![Some(reason.to_owned()); candidates],
            src: Some(vec![PROJECT_ROOT.to_owned()]),
            names: Some(names),
            kept: FxHashSet::default(),
        }
    }

    /// The first import, by file then position, that the block makes resolve although no
    /// candidate taken was taken for it, into a file below a source root other than the
    /// importing file's own: the rank of the candidate that root is, and why it stays out. Such
    /// an import is of a candidate not taken, or of none (below several directories, a name of
    /// the standard library); nothing shows the file it would name is the one meant.
    fn by_chance(&self, trial: &SourceRootTrial<'_>) -> Option<(usize, String)> {
        let names = self.names.as_ref()?;
        let tree = &trial.missed.tree;
        tree.iter().enumerate().find_map(|(i, f)| {
            let own = names.root_of(tree, i);
            (f.imports().iter().enumerate())
                .filter(|(k, _)| !self.kept.contains(&(i, *k)))
                .find_map(|(_, imp)| {
                    let name = names.imported(i, imp)?;
                    let target = names.target(&name)?;
                    let other = (names.root_of(tree, target.file)).filter(|r| Some(*r) != own)?;
                    let n = trial
                        .missed
                        .ranked
                        .iter()
                        .position(|(dir, _)| dir == other)?;
                    let importer = (trial.shown)(&f.path);
                    Some((
                        n,
                        format!(
                            "`{name}` in {importer} would name {} below source root `{other}`, \
                             not the one of {importer}: heki cannot tell it is the file meant",
                            Target::describe(Some(target), tree, trial.shown)
                        ),
                    ))
                })
        })
    }
}

/// Declarations of `project` (plus `left_out` files, if any) under `layout`, reusing already
/// parsed project files whose module identity is unchanged.
fn declarations_with_layout(
    project: Searched<'_>,
    left_out: &[LeftOutFile],
    layout: &ModuleLayout,
) -> ProjectDeclarations {
    let env = project.env;
    let reparsed_project: Vec<ParsedFile> = crate::par::each(
        project
            .files
            .iter()
            .filter(|f| {
                let (name, is_pkg) = crate::project::module_of(&f.rel, &f.path, layout);
                name != f.module_name
                    || is_pkg != f.is_package
                    || layout.root_package.is_some() != f.root_package.is_some()
            })
            .collect::<Vec<_>>(),
        |f| {
            crate::project::ProjectFile::new(
                &f.path,
                f.rel.clone(),
                f.source.clone(),
                layout,
                &env.cfg.test_files,
            )
            .parse(env.runtime)
        },
    )
    .into_iter()
    .filter_map(Result::ok)
    .collect();
    let reparsed_left_out: Vec<ParsedFile> = crate::par::each(
        left_out
            .iter()
            .filter_map(|file| file.read.as_ref())
            .collect::<Vec<_>>(),
        |facts| {
            crate::project::ProjectFile::new(
                &facts.path,
                facts.rel.clone(),
                facts.source.clone(),
                layout,
                &env.cfg.test_files,
            )
            .parse(env.runtime)
        },
    )
    .into_iter()
    .filter_map(Result::ok)
    .collect();
    let changed_paths: FxHashSet<&Path> =
        reparsed_project.iter().map(|f| f.path.as_path()).collect();
    let mut inputs: Vec<heki_effect::ModuleInput<'_>> = project
        .files
        .iter()
        .filter(|f| !changed_paths.contains(f.path.as_path()))
        .map(ParsedFile::input)
        .collect();
    inputs.extend(reparsed_project.iter().map(ParsedFile::input));
    inputs.extend(reparsed_left_out.iter().map(ParsedFile::input));
    let unread: Vec<_> = (project.errors.iter())
        .map(|e| crate::project::unread_module(&e.path, &env.root, layout))
        .collect();
    heki_effect::project_declarations(&inputs, &unread, &env.kb)
        .with_data_directories(project.data_directories.clone())
}

fn contract_change_text(
    configured: &[crate::contracts::ConfiguredName<'_>],
    rows: &[(&str, &str, &[&str])],
    decls: &ProjectDecls,
    trial: Option<(Searched<'_>, &[LeftOutFile], &ModuleLayout)>,
) -> Option<String> {
    let read = |p: &crate::DottedPattern, fqn: &str, q: &str| {
        (p.matches_def(fqn, q), p.names_within(fqn, q))
    };
    let (decls_now, decls_then) = match trial {
        Some((project, left_out, layout)) => (
            (!left_out.is_empty())
                .then(|| declarations_with_layout(project, left_out, &project.env.layout)),
            Some(declarations_with_layout(project, left_out, layout)),
        ),
        None => (None, None),
    };
    let now = decls_now.as_ref().map_or(decls, |d| &**d.decls());
    let then = decls_then.as_ref().map(|d| &**d.decls());
    crate::contracts::first_name_change(configured, rows, (now, then), read)
        .map(|change| change.describe())
}

fn file_definitions(f: &ParsedFile) -> impl Iterator<Item = &str> {
    f.ir.functions.iter().map(|g| g.qualname.as_str())
}
