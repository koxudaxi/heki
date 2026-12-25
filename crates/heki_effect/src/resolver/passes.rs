//! Both passes of the project declarations ([`DeclPasses`]): made for the whole project, and kept
//! up to date as files change. The modules that changed together are put in a pass together, so
//! the indexes the pass derives from every module are made and compared once, however many files
//! changed.

use super::{
    DerivedPasses, KeyKind, ModuleDecls, ModuleFound, ProjectDecls, complete_decls,
    dotted_prefixes, fields, names_in_one, structural_decls,
};
use crate::{DeclKeys, ModuleInput, positions};
use heki_kb::EffectiveEcosystemKb;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Both passes of [`project_decls_for`] over the whole project, kept up to date as files change
/// ([`crate::ProjectIndex::redeclare`]): pass 1 (`structural`: imports, classes and their bases,
/// signatures; a function of each module's text alone) and pass 2 (`completed`: pass 1 plus the
/// instance attribute and module global types inferred against pass 1). Inference never sees
/// inferred types, so a module's completed declarations do not depend on the order in which
/// modules were edited.
#[derive(Debug, Default)]
pub struct DeclPasses {
    structural: ProjectDecls,
    completed: ProjectDecls,
}

/// A module on its way into a pass.
pub(crate) struct Placed {
    name: String,
    /// `None` for a module no file defines any more.
    decls: Option<Arc<ModuleDecls>>,
    against: Against,
    /// Whether the pass holds a module of the name.
    held: bool,
}

/// A pass before modules were put in it ([`ProjectDecls::put`]): its indexes and the answers it
/// had found. Its modules are in the pass after it, but for those put there.
pub(crate) struct EarlierPass {
    pass: ProjectDecls,
    /// The modules put, as they were (`None`: there was none of the name).
    modules: Vec<(String, Option<Arc<ModuleDecls>>)>,
}

impl EarlierPass {
    /// The pass with its modules, from `now`, the one after it.
    pub(crate) fn whole(self, now: &ProjectDecls) -> ProjectDecls {
        let mut modules = now.modules.clone();
        for (name, module) in self.modules {
            match module {
                Some(module) => modules.insert(module),
                None => {
                    modules.remove(&name);
                }
            }
        }
        ProjectDecls {
            modules,
            data_directories: now.data_directories.clone(),
            ..self.pass
        }
    }
}

/// How the declarations of a module compare with the ones a pass holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Against {
    /// The pass stays as it is: they are the held ones, or those of a file that does not define
    /// its module (a `.pyi` stub next to its `.py` implementation).
    Same,
    /// They are the held ones but for where they are in the module's text.
    Moved,
    Differ,
}

/// A module on its way into the second pass.
pub(crate) struct Completed {
    placed: Placed,
    /// What completing its text read of pass 1.
    pub(crate) reads: DeclKeys,
    /// Whether its classes have other bases than the held ones, or it is new or gone.
    rebased: bool,
}

impl Placed {
    /// The declarations `decls` of the text of `input`. `owner`: its file defines the module.
    fn of(input: &ModuleInput<'_>, decls: ModuleDecls, owner: bool, pass: &ProjectDecls) -> Self {
        let held = pass.modules.get(&input.module_name).map(|held| &**held);
        let against = match held {
            _ if !owner => Against::Same,
            Some(held) if *held == decls => Against::Same,
            Some(held) if positions::relocation(&input.path, held, &decls).is_some() => {
                Against::Moved
            }
            _ => Against::Differ,
        };
        Self {
            name: input.module_name.clone(),
            decls: Some(Arc::new(decls)),
            against,
            held: held.is_some(),
        }
    }

    /// Whether the pass stays as it is.
    pub(crate) fn stays(&self) -> bool {
        self.against == Against::Same
    }

    pub(crate) fn restructures(&self) -> bool {
        self.against == Against::Differ
    }
}

impl Completed {
    /// A module of no text, or of none heki reads again.
    fn unread(placed: Placed) -> Self {
        Self {
            placed,
            reads: DeclKeys::default(),
            rebased: true,
        }
    }

    /// Whether the pass stays as it is.
    pub(crate) fn stays(&self) -> bool {
        self.placed.stays()
    }

    /// The declarations of a text, and what completing them read.
    pub(crate) fn own(&self) -> (Arc<ModuleDecls>, DeclKeys) {
        let decls = self.placed.decls.as_ref().expect("a text has declarations");
        (Arc::clone(decls), self.reads.clone())
    }

    /// Whether every reader sees the declarations it saw, when `structure` is the module in pass
    /// 1: they are the held ones, or only moved with the module's text. Moved ones are put in
    /// place, and nothing changed: the reports of other files that show their places are checked
    /// again as those of any place of the file are.
    fn reads_the_same(&self, structure: &Placed) -> bool {
        match self.placed.against {
            Against::Same => true,
            Against::Moved => structure.against != Against::Differ,
            Against::Differ => false,
        }
    }
}

impl DeclPasses {
    /// From the completed declarations of every module (`.py` implementations after `.pyi`
    /// stubs sharing a module name, so that they win), with pass 1 projected from them
    /// ([`ModuleDecls::structural`]): what an edit computes as pass 1 of an unchanged module may
    /// differ from it. The language server's engine keeps the passes its load made instead
    /// ([`crate::summarize_project_with_reads`]).
    pub fn new(completed: impl IntoIterator<Item = Arc<ModuleDecls>>) -> Self {
        let completed: Vec<Arc<ModuleDecls>> = completed.into_iter().collect();
        Self {
            structural: ProjectDecls::new(completed.iter().map(|d| d.structural())),
            completed: ProjectDecls::new(completed),
        }
    }

    /// Both passes from the completed declarations of every module, in the order [`Self::new`]
    /// takes them, with pass 1 from `pass1` where it holds the module's ([`Self::pass1_differing`])
    /// and projected from the completed ones elsewhere.
    pub fn of_passes(
        completed: impl IntoIterator<Item = Arc<ModuleDecls>>,
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
    ) -> Self {
        let completed: Vec<Arc<ModuleDecls>> = completed.into_iter().collect();
        Self {
            structural: ProjectDecls::new(Self::pass1_from(&completed, pass1)),
            completed: ProjectDecls::new(completed),
        }
    }

    /// [`Self::of_passes`], with the indexes [`Self::derived`] gave of passes over the same
    /// modules instead of deriving them again.
    pub fn of_passes_derived(
        completed: Vec<Arc<ModuleDecls>>,
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
        derived: DerivedPasses,
    ) -> Self {
        Self {
            structural: ProjectDecls::with_derived(
                Self::pass1_from(&completed, pass1),
                derived.structural,
            ),
            completed: ProjectDecls::with_derived(completed, derived.completed),
        }
    }

    /// Pass 1 of each of the `completed` declarations, in their order: the module's own from
    /// `pass1` where it holds one, else projected from the completed ones
    /// ([`ModuleDecls::structural`]).
    fn pass1_from(
        completed: &[Arc<ModuleDecls>],
        pass1: &FxHashMap<String, Arc<ModuleDecls>>,
    ) -> Vec<Arc<ModuleDecls>> {
        (completed.par_iter())
            .map(|d| match pass1.get(&d.module_name) {
                Some(held) => Arc::clone(held),
                None => Arc::new(d.structural()),
            })
            .collect()
    }

    /// The indexes both passes derive from their modules ([`Self::of_passes_derived`]).
    pub fn derived(&self) -> DerivedPasses {
        DerivedPasses {
            structural: self.structural.derived(),
            completed: self.completed.derived(),
        }
    }

    /// The modules whose pass 1 is not the projection of their completed declarations
    /// ([`ModuleDecls::structural`]), with that pass 1: what [`Self::of_passes`] needs besides the
    /// completed declarations to make these passes again.
    pub fn pass1_differing(&self) -> Vec<(String, Arc<ModuleDecls>)> {
        let names: Vec<&String> = self.structural.modules.keys().collect();
        let modules =
            (names.into_par_iter()).filter_map(|name| Some((name.clone(), self.pass1_of(name)?)));
        let mut out: Vec<(String, Arc<ModuleDecls>)> = modules.collect();
        out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Pass 1 of the module `name`, when it is not the projection of its completed
    /// declarations.
    pub fn pass1_of(&self, name: &str) -> Option<Arc<ModuleDecls>> {
        let pass1 = self.structural.modules.get(name)?;
        let completed = self.completed.module(name)?;
        (completed.structural() != **pass1).then(|| Arc::clone(pass1))
    }

    /// Pass 1 of the module `name`: what its text declares, without completion.
    pub fn structural_of(&self, name: &str) -> Option<&ModuleDecls> {
        self.structural.modules.get(name).map(|m| &**m)
    }

    /// The declarations summaries and rules resolve names through.
    pub fn completed(&self) -> &ProjectDecls {
        &self.completed
    }

    /// [`ProjectDecls::set_data_directories`] of [`Self::completed`].
    pub fn set_data_directories(&mut self, found: BTreeMap<String, ModuleFound>) -> DeclKeys {
        self.completed.set_data_directories(found)
    }

    /// [`Self::completed`], dropping pass 1.
    pub(crate) fn into_completed(self) -> ProjectDecls {
        self.completed
    }

    /// Pass 1 of the text of `input`. `owner`: its file defines the module.
    pub(crate) fn structure(
        &self,
        input: &ModuleInput<'_>,
        owner: bool,
        kb: &EffectiveEcosystemKb,
    ) -> Placed {
        Placed::of(input, structural_decls(input, kb), owner, &self.structural)
    }

    /// The completed declarations of the text of `input`, whose pass 1 is `structure`, against
    /// the pass 1 held now.
    pub(crate) fn complete(
        &self,
        input: &ModuleInput<'_>,
        structure: &Placed,
        owner: bool,
        kb: &EffectiveEcosystemKb,
    ) -> Completed {
        let structural = structure.decls.as_ref().expect("a text has declarations");
        let structural = ModuleDecls::clone(structural);
        let (decls, reads) = complete_against(input, structural, &self.structural, kb);
        let rebased = (self.completed.modules.get(&input.module_name))
            .is_none_or(|held| !same_bases(held, &decls));
        Completed {
            placed: Placed::of(input, decls, owner, &self.completed),
            reads,
            rebased,
        }
    }

    /// A module in both passes whose completed declarations are known: heki cannot read its
    /// file, or the file defining it is gone and leaves it to another one of the same name.
    pub(crate) fn known(&self, decls: Arc<ModuleDecls>) -> (Placed, Completed) {
        let held = self.completed.modules.get(&decls.module_name);
        let against = match held {
            Some(held) if *held == decls => Against::Same,
            _ => Against::Differ,
        };
        let placed = |decls: Arc<ModuleDecls>| Placed {
            name: decls.module_name.clone(),
            decls: Some(decls),
            against,
            held: held.is_some(),
        };
        (
            placed(Arc::new(decls.structural())),
            Completed::unread(placed(decls)),
        )
    }

    /// The module `name` in both passes when no file defines it any more.
    pub(crate) fn gone(&self, name: &str) -> (Placed, Completed) {
        let held = self.completed.modules.contains_key(name);
        let placed = || Placed {
            name: name.to_owned(),
            decls: None,
            against: if held { Against::Differ } else { Against::Same },
            held,
        };
        (placed(), Completed::unread(placed()))
    }

    /// Put modules in pass 1 together, each named once. Returns what a completion reads
    /// differently.
    pub(crate) fn restructure<'p>(
        &mut self,
        modules: impl Iterator<Item = &'p Placed> + Clone,
    ) -> DeclKeys {
        let mut changed = DeclKeys::default();
        if let Some(before) = self.structural.put(modules.clone()) {
            changed = self.structural.index_changes(&before.pass);
            self.structural.join_changes(&before.pass, &mut changed);
            let differ = modules.filter(|m| m.against == Against::Differ);
            self.structural.module_changes(differ, &mut changed);
        }
        changed
    }

    /// Put modules in the second pass together, each named once, each with itself in pass 1,
    /// which holds them already ([`Self::restructure`]) and answers `restructured` differently
    /// since. Returns what the declarations answer differently, and as they were when they do.
    ///
    /// It is told by comparing the state before with the one after, both whole: an answer the
    /// modules in between would have changed and changed back is the one every analysis read.
    /// Each module that changed is a key of its own, so an analysis that read anything of one of
    /// them is told, whatever the others make of it.
    pub(crate) fn put_completed<'p>(
        &mut self,
        modules: impl Iterator<Item = (&'p Placed, &'p Completed)> + Clone,
        restructured: DeclKeys,
    ) -> (DeclKeys, Option<EarlierPass>) {
        let before = self.completed.put(modules.clone().map(|(_, m)| &m.placed));
        let mut differ = (modules)
            .filter(|(structure, completed)| !completed.reads_the_same(structure))
            .map(|(_, completed)| completed)
            .peekable();
        let Some(before) = before.filter(|_| differ.peek().is_some()) else {
            return Default::default();
        };
        let mut changed = restructured;
        // Completion names a base through the project (`complete_decls`), so the same pass 1 can
        // give a class other bases once a module it imports through changes: the hierarchy of the
        // completed declarations, which rules read, moves without pass 1's.
        if differ.clone().any(|m| m.rebased) {
            changed.extend(self.completed.index_changes(&before.pass));
        }
        self.completed.join_changes(&before.pass, &mut changed);
        (self.completed).module_changes(differ.map(|m| &m.placed), &mut changed);
        (changed, Some(before))
    }
}

impl ProjectDecls {
    /// Put the `modules` this pass does not hold in place, forgetting those that are gone, and
    /// give the pass as it was; `None` when it holds them all. The indexes are derived again from
    /// every module, once for all of them, because a base may be canonicalized through any module:
    /// as new declarations of the same modules derive them.
    fn put<'p>(&mut self, modules: impl Iterator<Item = &'p Placed>) -> Option<EarlierPass> {
        let mut changed = modules.filter(|m| !m.stays()).peekable();
        changed.peek()?;
        let mut now = Self {
            modules: std::mem::take(&mut self.modules),
            data_directories: std::mem::take(&mut self.data_directories),
            ..Self::default()
        };
        let mut were = Vec::new();
        for module in changed {
            were.push((module.name.clone(), now.modules.get(&module.name).cloned()));
            match &module.decls {
                Some(decls) => now.modules.insert(Arc::clone(decls)),
                None => {
                    now.modules.remove(&module.name);
                }
            }
        }
        now.build_indexes();
        Some(EarlierPass {
            pass: std::mem::replace(self, now),
            modules: were,
        })
    }

    /// Note in `changed` each module of `modules`, and for one that appeared or is gone the
    /// directories without `__init__.py` above it: the first module below one makes the directory
    /// a namespace package, the last one to go ends it ([`ProjectDecls::module_found`]).
    fn module_changes<'p>(
        &self,
        modules: impl Iterator<Item = &'p Placed>,
        changed: &mut DeclKeys,
    ) {
        for module in modules {
            changed.insert(KeyKind::Module, &module.name);
            if module.held && module.decls.is_some() {
                continue;
            }
            for package in dotted_prefixes(&module.name) {
                if !self.modules.contains_key(package) {
                    changed.insert(KeyKind::Module, package);
                }
            }
        }
    }

    /// Note in `out` what the joins of these declarations give differently than those of
    /// `before`: what other modules' stores change (`Self::elsewhere`), what the modules bind to
    /// read-only container fields (`Self::field_values`), which classes implement each protocol,
    /// and the modules whose public interface changed ([`Self::public_changes`]).
    fn join_changes(&self, before: &Self, out: &mut DeclKeys) {
        self.public_changes(before, out);
        // Completion finds the calls whose receiver a type tells ([`SparseDecls::taken_by_type`]).
        self.taken_changes(before, out);
        for key in before.elsewhere.changes(&self.elsewhere) {
            out.insert(KeyKind::GrownGlobal, &key);
        }
        for key in before.field_values.keys().chain(self.field_values.keys()) {
            if before.field_values.get(key) != self.field_values.get(key) {
                out.insert(KeyKind::ClassFact, &fields::field_key(&key.0, &key.1));
            }
        }
        for key in before.held_values.keys().chain(self.held_values.keys()) {
            if before.held_values.get(key) != self.held_values.get(key) {
                out.insert(KeyKind::ClassFact, &fields::held_key(&key.0, &key.1));
            }
        }
        // The stores of the completed declarations decide some of the owners
        // (`Self::rebound_by_store_owners`), also when no base moved.
        for class in names_in_one(&before.rebound_owners, &self.rebound_owners) {
            out.insert(KeyKind::ReboundOwner, class);
        }
        // Completion finds the members a class takes from its library bases
        // ([`SparseDecls::library_members`]), so the classes implementing a protocol can move
        // with the completed declarations alone: a signature edit of a method they keep beside
        // them, or a member the class now declares itself.
        for p in before.protocols.keys().chain(self.protocols.keys()) {
            if before.protocols.get(p) != self.protocols.get(p) {
                out.insert(KeyKind::Protocol, p);
            }
        }
    }
}

/// Whether two declarations of one module give each of its classes the same bases.
fn same_bases(a: &ModuleDecls, b: &ModuleDecls) -> bool {
    a.classes.len() == b.classes.len()
        && (a.classes.iter())
            .all(|(name, c)| b.classes.get(name).is_some_and(|d| d.bases == c.bases))
}

/// A module's completed declarations against pass 1 without updating it (a `.pyi` stub next to
/// its `.py` implementation, whose declarations win), and, with `track`, what the completion
/// read.
pub(crate) fn own_module_decls(
    input: &ModuleInput<'_>,
    kb: &EffectiveEcosystemKb,
    passes: &DeclPasses,
    track: bool,
) -> (Arc<ModuleDecls>, DeclKeys) {
    let structural = structural_decls(input, kb);
    complete_tracked(input, structural, &passes.structural, kb, track)
}

/// A module's `structural` declarations completed against `pass1`, with what the completion
/// read when `track` is set.
fn complete_tracked(
    input: &ModuleInput<'_>,
    structural: ModuleDecls,
    pass1: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
    track: bool,
) -> (Arc<ModuleDecls>, DeclKeys) {
    let (completed, reads) = if track {
        complete_against(input, structural, pass1, kb)
    } else {
        // Without `track` the completion records nothing.
        let completed = complete_decls(input, structural, pass1, kb);
        (completed, DeclKeys::default())
    };
    (Arc::new(completed), reads)
}

/// [`complete_decls`] with what it read of `pass1`.
fn complete_against(
    input: &ModuleInput<'_>,
    structural: ModuleDecls,
    pass1: &ProjectDecls,
    kb: &EffectiveEcosystemKb,
) -> (ModuleDecls, DeclKeys) {
    pass1.record(|| complete_decls(input, structural, pass1, kb))
}

/// Build the project declarations used for summarization, both passes: the structural
/// declarations of `modules` (plus the pass 1 of `others`, whose completed declarations are
/// known), then Priority 3 attribute types and global types inferred against them. Also returns
/// each module's own completed declarations, with what its completion read when `track` is set.
pub(crate) fn project_decls_for(
    modules: &[ModuleInput<'_>],
    kb: &EffectiveEcosystemKb,
    others: Option<Vec<(PathBuf, Arc<ModuleDecls>)>>,
    track: bool,
) -> (DeclPasses, Vec<(Arc<ModuleDecls>, DeclKeys)>) {
    // The owner of a module name several files share comes last, so its declarations win
    // (`crate::module_precedence`).
    let order = |items: Vec<(PathBuf, Arc<ModuleDecls>)>| {
        let mut items = items;
        items.sort_by(|(a, _), (b, _)| {
            crate::module_precedence(a).cmp(&crate::module_precedence(b))
        });
        items.into_iter().map(|(_, d)| d)
    };
    // A module's structural declarations depend on it and the catalog only (indexed collect:
    // input order).
    let structural: Vec<(PathBuf, Arc<ModuleDecls>)> = modules
        .par_iter()
        .map(|m| (m.path.clone(), Arc::new(structural_decls(m, kb))))
        .collect();
    let others = others.unwrap_or_default();
    let pass1 = ProjectDecls::new(order(
        others
            .iter()
            .map(|(path, d)| (path.clone(), Arc::new(d.structural())))
            .chain(structural.iter().cloned())
            .collect(),
    ));
    // A module's completion depends on it and pass 1 only (indexed collect: input order); a
    // recording keeps the reads of the thread it runs on, so each module records its own.
    let own: Vec<(Arc<ModuleDecls>, DeclKeys)> = modules
        .par_iter()
        .zip(&structural)
        .map(|(m, (_, d))| complete_tracked(m, ModuleDecls::clone(d), &pass1, kb, track))
        .collect();
    let completed = structural
        .iter()
        .zip(&own)
        .map(|((path, _), (d, _))| (path.clone(), Arc::clone(d)));
    let completed = ProjectDecls::new(order(others.into_iter().chain(completed).collect()));
    let passes = DeclPasses {
        structural: pass1,
        completed,
    };
    (passes, own)
}
