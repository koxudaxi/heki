//! The source roots a project misses: the directories that, made source roots, resolve imports
//! that name no project module now, and the trial that says which of them may enter `src`.
//! `heki recommend` lists them with the trial's verdicts, and `heki check` says in one line how
//! many imports it does not follow for want of them ([`missed_line`]).

mod by_path;

use super::{MAX_EXAMPLES, MAX_LISTED, blind_spots::Code, block};
use crate::project::{
    FileError, ParsedFile, Project, ProjectEnv, display_path, module_of, parse_source, rel_posix,
};
use crate::unmatched::reached::{first_reaching, reaches};
pub use by_path::ImportsByPath;
use heki_ast::{LineIndex, Span};
use heki_diagnostics::RatchetBaseline;
use heki_effect::code_kind;
use heki_effect::{
    ModuleFound, ModuleLayout, ProjectTree, is_source_dir, is_stub, module_name_for_path,
    module_precedence, module_prefix,
};
use heki_env::HekiConfig;
use heki_ir::{ConstLiteral, InstKind};
use heki_semantic::{ModuleImport, StarImport, loaded_module};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Serialize;
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The share of the project's own imports (one in a hundred) that those heki does not follow are
/// at least for `heki check` to say a line about them.
const MISSED_SHARE: usize = 100;

/// Where a key goes in a project without heki settings, as the line says it.
const SETTINGS_PLACE: &str = " in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`";

/// The most directories the source-root trial tries, those resolving the most imports first.
pub const MAX_SOURCE_ROOT_TRIALS: usize = 8;

/// A directory that, made a source root, resolves imports that name no project module now, or
/// names the project's own package as it is installed.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct SourceRoot {
    /// Relative to the project root.
    pub directory: String,
    /// The imports of its files that name no project module now.
    pub imports: usize,
    /// The first 50 of them.
    pub examples: Vec<ImportAt>,
    /// The package directly below it that the project is named after or its build settings
    /// install from it.
    pub holds: Option<String>,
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
/// below directories that are no source root: how many, the directories, and the `src` key the
/// trial proposes, or why it proposes none; then on those that name files by their path from the
/// project root ([`ImportsByPath`]). `None` with `src` set. Those of a kind that are few
/// ([`MISSED_SHARE`]) are left out, and the trial does not run for few.
pub fn missed_line(
    project: Searched<'_>,
    baseline: Option<&RatchetBaseline>,
    shown: &dyn Fn(&Path) -> String,
) -> Option<String> {
    if project.env.cfg.src.is_some() {
        return None;
    }
    // A project with settings has one file they are read from.
    let place = if project.env.cfg.configured {
        ""
    } else {
        SETTINGS_PLACE
    };
    let missed = Missed::of(project, Some(&[]));
    let followed = missed.resolved_now.len();
    let tells = |count: usize| count > 0 && count * MISSED_SHARE >= followed + count;
    let by_path = (missed.by_path.iter().filter(|b| tells(b.imports))).map(|b| b.line(place));
    let mut lines: Vec<String> = by_path.collect();
    if tells(missed.imports) {
        lines.insert(0, below_line(&missed.tried(baseline, shown), place));
    }
    (!lines.is_empty()).then(|| lines.join(". "))
}

/// What [`missed_line`] says of the directories that are no source root, of which `roots` has one.
fn below_line(roots: &SourceRoots, place: &str) -> String {
    // A directory that only holds the project's package has no import to tell of.
    let (proposed, refused): (Vec<&SourceRoot>, Vec<&SourceRoot>) = (roots.candidates.iter())
        .filter(|root| root.imports > 0)
        .partition(|root| root.in_block);
    let src = roots.src.as_ref().filter(|_| !proposed.is_empty());
    let told = if src.is_some() { &proposed } else { &refused };
    let are = if told.len() == 1 {
        "is no source root"
    } else {
        "are no source roots"
    };
    let (imports, below) = imports_below(told);
    let mut line = format!(
        "{imports} import(s) name files below {below}, which {are}, so heki did not follow them"
    );
    if let Some(src) = src {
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
    line
}

/// How many imports name the files of `roots`, and the first of the directories.
fn imports_below(roots: &[&SourceRoot]) -> (usize, String) {
    let directories: Vec<&str> = roots.iter().map(|root| root.directory.as_str()).collect();
    (
        roots.iter().map(|root| root.imports).sum(),
        listed(&directories),
    )
}

/// The first of `directories`, as a line names them.
fn listed(directories: &[&str]) -> String {
    let mut named: Vec<String> = (directories.iter().take(MAX_EXAMPLES))
        .map(|directory| format!("`{directory}`"))
        .collect();
    if directories.len() > MAX_EXAMPLES {
        named.push("...".to_owned());
    }
    named.join(", ")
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
    pub(super) by_path: Option<ImportsByPath>,
    /// The dotted paths of the project's files below the candidate directories that imports
    /// name (`config.env` of `backend/config/env.py`), and of those they name by the path from
    /// the project root.
    below: FxHashSet<String>,
    /// The files `src` names otherwise than heki names them now.
    pub(super) renamed: Renamed,
}

impl SourceRoots {
    /// Whether the dotted name `name` is under a dotted path by which imports heki does not
    /// follow name a project file.
    pub fn names_project_file(&self, name: &str) -> bool {
        !self.below.is_empty() && module_prefix(name, |p| self.below.contains(p)).is_some()
    }
}

/// The module names, without `src` and with it, of the files `src` renames; none without a `src`
/// to set. A file leaves what a pattern names by the one, and enters it by the other.
#[derive(Debug, Default)]
pub(super) struct Renamed {
    pub(super) files: Vec<String>,
}

impl Renamed {
    fn names(&self) -> BTreeSet<&str> {
        self.files.iter().map(String::as_str).collect()
    }

    /// Whether an entry of a contract of `config` can name code of one of them.
    pub(super) fn is_named_by(&self, config: &HekiConfig) -> bool {
        first_reaching(config, &self.names()).is_some()
    }

    /// Whether `pattern`, which names modules, can name one of them; a group (`<project>`) names
    /// every module of the project.
    pub(super) fn has_module_of(&self, pattern: &str) -> bool {
        !self.files.is_empty() && (pattern.starts_with('<') || reaches(pattern, &self.names()))
    }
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

    fn star_imports(&self) -> &[StarImport] {
        match &self.read {
            Read::Analyzed(f) => &f.semantic.star_imports,
            Read::LeftOut(facts) => &facts.star_imports,
            Read::Unread => &[],
        }
    }

    /// How many imports it has, the star imports included.
    fn import_count(&self) -> usize {
        self.imports().len() + self.star_imports().len()
    }

    /// The level and the place of its import `k`, the star imports counted after the others.
    fn import(&self, k: usize) -> (u32, Span) {
        let imports = self.imports();
        match imports.get(k) {
            Some(import) => (import.level, import.span),
            None => {
                let star = &self.star_imports()[k - imports.len()];
                (star.level, star.span)
            }
        }
    }
}

/// What the advice uses of a file the paths given leave out.
#[derive(Debug)]
pub struct LeftOutFacts {
    pub(super) path: PathBuf,
    pub(super) rel: String,
    imports: Vec<ModuleImport>,
    star_imports: Vec<StarImport>,
    spelled: Vec<String>,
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
                source,
                &env.layout,
                env.runtime,
                &env.cfg.test_files,
            )
            .ok()?;
            Some(LeftOutFacts {
                spelled: spelled_modules(&f),
                imports: f.analysis.semantic.imports,
                star_imports: f.analysis.semantic.star_imports,
                path: f.path,
                rel: f.rel,
            })
        });
        Self { path, read }
    }
}

/// The texts of `file` that an import by name may take, for the names of the project to decide: any
/// in a file that imports so, else those of module and class bodies with a dot after a name, which
/// other modules read as constants. An f-string counts up to the last dot of its start.
pub fn spelled_modules(file: &ParsedFile) -> Vec<String> {
    let imports = file.source.contains("import_module") || file.source.contains("__import__");
    let mut out: Vec<&str> = Vec::new();
    let functions = file.ir.functions.iter();
    for f in functions.filter(|f| imports || f.is_module_body || f.is_class_body) {
        out.extend((f.str_heads.iter()).filter_map(|(_, head)| head.get(..=head.rfind('.')?)));
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let InstKind::Const { literal, .. } = &inst.kind
                && let ConstLiteral::Str(text) = literal
            {
                out.push(text);
            }
        }
    }
    out.retain(|text| imports || text.find('.').is_some_and(|dot| dot > 0));
    // No path is longer, and without the prose an edit of a docstring starts no new search.
    out.retain(|text| text.len() <= 4096 && !text.contains(char::is_whitespace));
    out.into_iter().map(str::to_owned).collect()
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

    /// The dotted name the import `k` of file `i` names, the star imports counted after the
    /// others: the module of `import a.b` and of a star import, the name `from` imports below its
    /// module, the module of a relative import resolved from the file's own (`None` when it climbs
    /// past the top).
    fn imported(&self, tree: &[TreeFile<'_>], i: usize, k: usize) -> Option<String> {
        let (module, is_package) = &self.files[i];
        let root = self.layout.root_package.as_deref();
        let imports = tree[i].imports();
        if let Some(imp) = imports.get(k) {
            return heki_semantic::imported_name(module, *is_package, imp, root);
        }
        let star = &tree[i].star_imports()[k - imports.len()];
        let from = star.module.as_deref();
        heki_semantic::loaded_module(module, *is_package, star.level, from, root)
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

/// The module name the project file `rel` is installed under ([`code_kind::installed_name`]).
pub(super) fn installed_name(env: &ProjectEnv, rel: &str) -> Option<String> {
    let holds_init = |dir: &str| env.root.join(dir).join("__init__.py").is_file();
    code_kind::installed_name(&env.cfg, rel, &holds_init)
}

/// Whether an import of `module`, which no file of the project has as its name, is one of the
/// standard library or of a package the catalog covers. The project's own packages (`own`, the
/// top-level names its files are installed under) may be among those the catalog covers: in the
/// repository of a library, its name is the project's code.
fn outside(env: &ProjectEnv, own: &FxHashSet<String>, module: &str) -> bool {
    let top = module.split('.').next().unwrap_or(module);
    let covered = heki_env::is_stdlib_module(top) || env.kb.is_opaque_to_layer3(top);
    covered && !own.contains(top)
}

/// One import of a file that names no project module now.
struct Unresolved {
    file: usize,
    /// Its index among the file's imports ([`TreeFile::import`]).
    import: usize,
    name: String,
}

/// A candidate directory of the search.
struct Candidate {
    directory: String,
    /// [`SourceRoot::holds`].
    holds: Option<String>,
    /// The imports that name its files and no project module now.
    imports: Vec<Unresolved>,
}

/// The imports of a project the search looked at.
pub(super) struct Missed<'p> {
    project: Searched<'p>,
    /// The files the paths given leave out, `None` when there are more than heki reads.
    left_out: Option<&'p [LeftOutFile]>,
    /// Every Python file below the project root, and its module name now.
    tree: Vec<TreeFile<'p>>,
    current: Names,
    /// How many candidate directories there are, and how many imports name files below them.
    total: usize,
    imports: usize,
    /// The first of them, which are counted, tried and listed: those that hold the project's own
    /// package, then the others, the most imports first.
    listed: Vec<Candidate>,
    /// The imports that name a project module now, by file, then index ([`Names::imported`]).
    resolved_now: Vec<(usize, usize)>,
    by_path: Option<ImportsByPath>,
    /// [`SourceRoots::below`].
    below: FxHashSet<String>,
}

impl<'p> Missed<'p> {
    pub(super) fn of(project: Searched<'p>, left_out: Option<&'p [LeftOutFile]>) -> Self {
        let (env, disk) = (project.env, ProjectTree::disk());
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
        // A `src` the configuration sets is a decision on where the project's package is.
        let detected = env.cfg.src.is_none();
        let mut holding: BTreeMap<String, String> = BTreeMap::new();
        let mut own: FxHashSet<String> = FxHashSet::default();
        for f in project.files {
            let is_own = Code::of(&f.rel, &env.cfg.test_files) == Code::Own;
            let parts: Vec<&str> = f.rel.split('/').collect();
            let installed = installed_name(env, &f.rel);
            let package = installed.as_ref().and_then(|name| name.split('.').next());
            own.extend(package.map(str::to_owned));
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
                let Some((dotted, _)) = dotted else {
                    continue;
                };
                // A file of `dir` itself is in no package below it.
                if detected
                    && is_own
                    && i + 1 < parts.len()
                    && let Some(package) = package.filter(|_| installed.as_ref() == Some(&dotted))
                    && !current.owners.contains_key(package)
                {
                    holding.insert(dir.clone(), package.to_owned());
                }
                if pairs.insert((dotted.clone(), dir.clone())) {
                    below.entry(dotted).or_insert((0, dir)).0 += 1;
                }
            }
        }
        let mut named_below: FxHashSet<String> = FxHashSet::default();
        let mut by_dir: BTreeMap<String, Vec<Unresolved>> = BTreeMap::new();
        let mut resolved_now: Vec<(usize, usize)> = Vec::new();
        for (i, f) in tree.iter().enumerate() {
            for k in 0..f.import_count() {
                let Some(name) = current.imported(&tree, i, k) else {
                    continue;
                };
                if current.target(&name).is_some() {
                    resolved_now.push((i, k));
                    continue;
                }
                // Only the files analyzed make candidates; the others are checked.
                let is_relative = f.import(k).0 > 0;
                if !matches!(f.read, Read::Analyzed(_)) || is_relative || outside(env, &own, &name)
                {
                    continue;
                }
                let Some(dotted) = module_prefix(&name, |p| below.contains_key(p)) else {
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
                    by_dir.entry(dir).or_default().push(Unresolved {
                        file: i,
                        import: k,
                        name: name.clone(),
                    });
                }
            }
        }
        for directory in holding.keys() {
            by_dir.entry(directory.clone()).or_default();
        }
        let total = by_dir.len();
        let imports = by_dir.values().map(Vec::len).sum();
        let mut listed: Vec<Candidate> = (by_dir.into_iter())
            .map(|(directory, imports)| Candidate {
                holds: holding.remove(&directory),
                directory,
                imports,
            })
            .collect();
        // By name among equals, as the map gave them. A directory with imports to tell of stays in
        // the list whatever the number of those that only hold a package.
        let rank = |root: &Candidate| (root.holds.is_none(), Reverse(root.imports.len()));
        listed.sort_by_key(|root| (root.imports.is_empty(), rank(root)));
        listed.truncate(MAX_LISTED);
        listed.sort_by_key(rank);
        let by_path = ImportsByPath::of(project, (&tree, &current, &own), &mut named_below);
        Self {
            project,
            left_out,
            tree,
            current,
            total,
            imports,
            listed,
            resolved_now,
            by_path,
            below: named_below,
        }
    }

    /// The source-root trial (no analysis: it computes the module names `heki check` would give the
    /// files with `src` set, and resolves the imports by them as heki's index does). A candidate is
    /// a directory below the project root, neither a source root nor a regular package, below which
    /// the dotted path of an import that names no project module now is a file
    /// (`backend/config/env.py` for `import config.env`), or directly below which the project's own
    /// package is ([`installed_name`]). An import of the standard library or of a package the catalog
    /// covers, the project's own left aside, is no candidate's, and neither is one whose path is
    /// below several directories none of which holds the importing file. The candidates holding the
    /// project's package, then those resolving the most imports are tried first, each with the ones already taken, over every Python file below the project
    /// root (those [`Self::left_out`] holds, the files the paths given leave out, included; when it is
    /// `None`, there are more than heki reads, and none is tried): one enters the block when its
    /// imports resolve into its own files, no two files of one kind define one module that did not
    /// before, every import that resolves now and every import of a candidate taken still names the
    /// same module of the same file, no entry of a contract can name code of a file it renames, and
    /// `baseline`'s entries name what they name now. The block is then judged whole: a
    /// candidate under which an import no candidate taken was taken for would name a file below
    /// another root than the importing file's stays out, and the others are tried again.
    pub(super) fn tried(
        mut self,
        baseline: Option<&RatchetBaseline>,
        shown: &dyn Fn(&Path) -> String,
    ) -> SourceRoots {
        let mut out = SourceRoots {
            total: self.total,
            by_path: self.by_path.take(),
            below: std::mem::take(&mut self.below),
            ..SourceRoots::default()
        };
        let (tree, listed) = (&self.tree, &self.listed);
        let spelled = tree.iter().map(|f| match &f.read {
            Read::Analyzed(f) => spelled_modules(f),
            Read::LeftOut(facts) => facts.spelled.clone(),
            Read::Unread => Vec::new(),
        });
        let trial = SourceRootTrial {
            missed: &self,
            spelled: spelled.collect(),
            baseline,
            shown,
        };
        // The block, judged whole: a candidate taken that makes an import no candidate taken was
        // taken for resolve into a file below another root than the importing file's is left out,
        // and the others are tried again without it.
        let block = if self.left_out.is_none() {
            Block::unverifiable(listed.len())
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
        for (n, root) in listed.iter().enumerate() {
            let imports = &root.imports;
            let examples = imports
                .iter()
                .take(MAX_LISTED)
                .map(|u| ImportAt {
                    path: shown(&tree[u.file].path),
                    line: LineIndex::from_source(&self.project.files[u.file].source)
                        .line(tree[u.file].import(u.import).1.start),
                    name: u.name.clone(),
                })
                .collect();
            let verdict = block.verdicts.get(n).cloned().unwrap_or_else(|| {
                Some(format!(
                    "not tried: only the first {MAX_SOURCE_ROOT_TRIALS} directories by imports are"
                ))
            });
            out.candidates.push(SourceRoot {
                directory: root.directory.clone(),
                imports: imports.len(),
                examples,
                holds: root.holds.clone(),
                in_block: verdict.is_none(),
                reason: verdict.unwrap_or_else(|| {
                    let why = if imports.is_empty() {
                        "it holds the project's own package"
                    } else {
                        "its imports resolve"
                    };
                    format!("{why}, and no import, contract, or baseline entry loses its module")
                }),
            });
        }
        if let Some(names) = &block.names {
            let renamed = self.renamed(names);
            out.renamed.files = renamed.map(str::to_owned).collect();
        }
        out.src = block.src;
        out
    }

    /// The module names, now and under `next`, of the files `next` renames.
    fn renamed<'n>(&'n self, next: &'n Names) -> impl Iterator<Item = &'n str> {
        let names = self.current.files.iter().zip(&next.files);
        names
            .map(|((now, _), (then, _))| [now.as_str(), then.as_str()])
            .filter(|[now, then]| now != then)
            .flatten()
    }
}

/// What the source-root trial reads: the project and every Python file below its root, their
/// module names now, the candidates by rank with their imports, the imports that resolve now,
/// and the baseline.
struct SourceRootTrial<'t> {
    missed: &'t Missed<'t>,
    /// Of each file, [`spelled_modules`].
    spelled: Vec<Vec<String>>,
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
        for (n, root) in self.missed.listed.iter().enumerate() {
            let (dir, imports) = (&root.directory, &root.imports);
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
            // A configured `src` replaces the detection, the workspace members' packages
            // included ([`ModuleLayout::detect`]): the block's layout names those files below
            // its roots, and the imports resolved now that it would change keep it out.
            let layout = ModuleLayout {
                source_roots: with.clone(),
                ..ModuleLayout::default()
            };
            let next = Names::under(&self.missed.tree, &layout);
            let prev = block.names.as_ref().unwrap_or(&self.missed.current);
            let reason = self.refusal(prev, &next, &layout, dir, imports, &kept);
            if reason.is_none() {
                accepted.push(dir);
                block.src = Some(with);
                kept.extend(imports.iter().map(|u| (u.file, u.import)));
                block.names = Some(next);
            }
            block.verdicts.push(reason);
        }
        block.kept = kept.into_iter().collect();
        block
    }

    /// Why the layout `next`, that of `prev` with `dir` a source root too, stays out of the
    /// block, or `None` when it may enter it. `imports` are the imports `dir` is tried for, and
    /// under `prev` each import of `kept` names what it must keep naming.
    fn refusal(
        &self,
        prev: &Names,
        next: &Names,
        layout: &ModuleLayout,
        dir: &str,
        imports: &[Unresolved],
        kept: &[(usize, usize)],
    ) -> Option<String> {
        let (tree, current, shown) = (&self.missed.tree, &self.missed.current, self.shown);
        let glob = (layout.source_roots.iter()).find(|root| heki_env::source_root(root).is_err());
        if let Some(root) = glob {
            return Some(format!("`src` would read `{root}` as a glob"));
        }
        // Each import the directory is tried for names one of its files, the one whose path
        // below it the import spells.
        for u in imports {
            let Some(t) = next.target(&u.name) else {
                return Some(format!("`{}` would still name no project module", u.name));
            };
            if next.root_of(tree, t.file) != Some(dir) {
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
        if let Some(files) = (next.shared.iter()).find(|f| !current.shared.contains(*f)) {
            let mut paths: Vec<String> = files.iter().map(|&i| shown(&tree[i].path)).collect();
            let last = paths.pop().unwrap_or_default();
            return Some(format!(
                "{} and {last} would each define module `{}`",
                paths.join(", "),
                next.files[files[0]].0
            ));
        }
        let is_built_in = |(name, _): &(String, bool)| heki_env::is_built_in_module(name);
        let mut names = current.files.iter().zip(&next.files);
        if let Some(n) = names.position(|(now, then)| is_built_in(then) && !is_built_in(now)) {
            let (path, name) = (shown(&tree[n].path), &next.files[n].0);
            let why = "which Python finds in itself first";
            return Some(format!("{path} would be named `{name}`, {why}"));
        }
        // The block as a whole keeps what an import that resolves now names, and what the imports
        // a candidate was taken for name: a later, deeper source root may rename those files. A
        // prefix still being a module is not enough (`backend` of `backend.lib.config.env` once
        // `backend/lib` is a source root): heki would follow the name into another file.
        let moved = kept.iter().find_map(|&(i, k)| {
            let name = prev.imported(tree, i, k)?;
            let moved = next.imported(tree, i, k);
            let was = prev.target(&name);
            let now = moved.as_deref().and_then(|n| next.target(n));
            (now != was).then(|| {
                format!(
                    "`{name}` in {} would name {}, not {}",
                    shown(&tree[i].path),
                    Target::describe(now, tree, shown),
                    Target::describe(was, tree, shown)
                )
            })
        });
        moved
            .or_else(|| self.text_change(next))
            .or_else(|| self.contract_change(next, layout))
            .or_else(|| self.baseline_change(next))
    }

    /// The first text that names a file `next` renames, or the new root or a package below it that
    /// holds one, or, relative to its own file, another module once `next` renames that file.
    fn text_change(&self, next: &Names) -> Option<String> {
        let (tree, current, shown) = (&self.missed.tree, &self.missed.current, self.shown);
        let (files, mut index) = (&current.files, FxHashMap::<&str, usize>::default());
        for (n, ((name, _), (then, _))) in files.iter().zip(&next.files).enumerate() {
            if name != then {
                index.insert(name, n);
                let dots = name.match_indices('.').map(|(dot, _)| dot);
                for dot in dots.filter(|dot| name.len() - dot <= then.len() + 1) {
                    index.entry(&name[..dot]).or_insert(n);
                }
            }
        }
        let texts = self.spelled.iter().enumerate();
        let mut texts = texts.flat_map(|(i, texts)| texts.iter().map(move |text| (i, text)));
        texts.find_map(|(i, text)| {
            let name = text.trim_end_matches('.');
            let (dots, rest) = name.split_at(name.find(|c| c != '.').unwrap_or(0));
            let from = |names: &Names| {
                let (by, is_package) = &names.files[i];
                let module = loaded_module(by, *is_package, dots.len() as u32, Some(rest), None)?;
                names.owners.get(&module).copied()
            };
            let is_name = |p: &str, n: usize| files[n].0 == p || p == name && p.contains('.');
            let named = module_prefix(name, |p| index.get(p).is_some_and(|n| is_name(p, *n)));
            let lost = || from(current).filter(|n| !dots.is_empty() && from(next) != Some(*n));
            let file = named.map(|named| index[named]).or_else(lost)?;
            let (by, file) = (shown(&tree[i].path), shown(&tree[file].path));
            let then = Target::describe(next.target(name), tree, shown);
            Some(format!("`{text}` in {by} would name {then}, not {file}"))
        })
    }

    /// The first entry of a contract that can name code of a file `next` renames, by its old name
    /// or its new one: a contract that loses code loses its reports without a word.
    fn contract_change(&self, next: &Names, layout: &ModuleLayout) -> Option<String> {
        let names = self.missed.renamed(next).collect();
        let entry = first_reaching(&self.missed.project.env.cfg, &names)?;
        Some(format!(
            "{entry} may name other code with it. To add it all the same, set `src = {}` and \
             compare `heki inspect --contracts` before and after",
            block::array(&layout.source_roots)
        ))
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
        let reason = format!(
            "not tried: the paths given leave out more Python files below the project root \
             than heki reads ({MAX_LISTED}), and a source root may change what those import"
        );
        Self {
            verdicts: vec![Some(reason); candidates.min(MAX_SOURCE_ROOT_TRIALS)],
            src: None,
            names: None,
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
            (0..f.import_count())
                .filter(|&k| !self.kept.contains(&(i, k)))
                .find_map(|k| {
                    let name = names.imported(tree, i, k)?;
                    let target = names.target(&name)?;
                    let other = (names.root_of(tree, target.file)).filter(|r| Some(*r) != own)?;
                    let mut tried = trial.missed.listed.iter();
                    let n = tried.position(|root| root.directory == other)?;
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
