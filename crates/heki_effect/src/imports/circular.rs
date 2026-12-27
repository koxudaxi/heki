//! Circular imports that fail (`IMP102`): the `from M import name` statements that raise
//! `ImportError` when a module of an import cycle is the first of its group imported in a
//! process, found by running the module bodies of the group in order through their import
//! sites ([`ImportGraph::circular_failures`]).
//!
//! A run claims a failure only from established facts: each hop of the chain runs whenever its
//! module loads and no handler takes the plain `ImportError` it passes on, `name` is no
//! submodule of `M`, `M` has not bound it (nor `__getattr__`, nor any name) before the import it
//! is paused at, and no other module binds it. Whatever else may load a module of the group while
//! the run goes on stops the run: an import heki cannot place, one it cannot name, a module
//! outside the group whose load may load one of the group, and, when some function or lazy
//! import of the project may load one, any code a module body runs before the failing import.
//!
//! Python has more ways to load a module than an import naming it: a hook, a name a star import
//! lists, a lazy import another module reads, a compiled extension. The runs follow none of them.
//! A failure is established only when every module its runs execute does nothing at its imports
//! but plain steps ([`Reach::first_special`]); [`CircularFailure::not_plain`] names one that may do
//! more, without telling whether that would change the run.

use super::established::writes_private_name;
use super::{
    CycleGroup, ImportFailure, ImportForm, ImportGraph, ImportHop, ModuleRef, Named, Target, Timing,
};
use crate::resolver::{Asker, ProjectDecls};
use heki_ir::walk::{Answer, BitSet, Budget, Closure, Greatest};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// A `from M import name` statement that raises `ImportError` when one of `entries` is the first
/// module of its import cycle group imported ([`ImportGraph::circular_failures`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircularFailure {
    /// The module of the statement, and the index of its site in [`ImportGraph::sites`].
    pub module: u32,
    pub site: usize,
    /// The module `M` the statement imports the name from, still loading, and the name.
    pub from: u32,
    pub name: String,
    /// The failure's import cycle group, by its index in [`ImportGraph::loading_groups`].
    pub group: u32,
    /// The modules whose import fails at the statement when no module of the group has loaded,
    /// ascending: modules of the group, and packages holding one whose import loads the group.
    pub entries: Vec<u32>,
    /// The hops of the first entry's load from the first module it runs (the entry, or a
    /// package of it that loads first) to `module`: each enters the module the next one leaves,
    /// and the one leaving `from` is where `from` is paused.
    pub chain: Vec<ImportHop>,
    /// The entries, and the modules of the chain of each one's load, not of the first's alone.
    pub involved: BTreeSet<u32>,
    /// A module the run of an entry executes, or one it loads, that may do more at its imports
    /// than plain steps ([`Reach::first_special`]), or whose code may call a function that does.
    pub not_plain: Option<u32>,
}

/// What a site may load anew ([`ImportGraph::may_load`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    Module(u32),
    /// Any module: heki cannot name what the site imports.
    Any,
}

/// A step of the load of a module: a site, and the length of the name of the project module it
/// loads, as a package holding a module loads before it. A refused import is the last of its site.
pub type Place = (usize, usize);

/// Whether the site may run while its module loads: in the module body (or a class body it
/// runs), or a lazy import whose reads heki cannot place.
fn may_run_while_loading(timing: Answer<Timing>) -> bool {
    matches!(timing, Answer::Known(Timing::Body) | Answer::Open)
}

/// Whether the site loads the module its target certainly loads ([`Target::certain`]) whenever
/// the module body passes it: in the body, on every path through it, not lazy.
fn always_loads(site: &super::ImportSite, target: &Target) -> bool {
    site.timing == Answer::Known(Timing::Body)
        && site.unconditional
        && !site.lazy
        && target.certain().is_some()
}

/// Whether the site may run after the module body has passed it: in a function, or a lazy
/// import, which loads at a read of its name, maybe in a function.
fn may_run_later(site: &super::ImportSite) -> bool {
    if matches!(site.timing, Answer::Known(Timing::TypeChecking)) {
        return false;
    }
    site.lazy
        || matches!(
            site.timing,
            Answer::Known(Timing::Function | Timing::Lazy) | Answer::Open
        )
}

impl CircularFailure {
    /// The import cycle of the failure: the hops of its chain from the one leaving `from`, then
    /// the hop of the failing import into `from`.
    pub fn cycle(&self) -> Vec<ImportHop> {
        let paused = (self.chain.iter())
            .position(|hop| hop.from == self.from)
            .expect("the chain leaves the module the name comes from");
        let closing = ImportHop {
            from: self.module,
            site: self.site,
            to: self.from,
            parent: false,
        };
        self.chain[paused..]
            .iter()
            .copied()
            .chain([closing])
            .collect()
    }
}

impl ImportGraph<'_> {
    /// The groups of project modules importing each other through the sites that may run while
    /// a module loads ([`Self::cycle_groups`]): the import cycle groups of `IMP102`.
    pub fn loading_groups(&self) -> Vec<CycleGroup> {
        self.cycle_groups(|site| may_run_while_loading(site.timing))
    }

    /// The sites (module, index) on every cycle of `group`, one of [`Self::loading_groups`]
    /// ([`Self::cycle_cuts`]): once the import of one runs only later, the group's modules import
    /// each other in no cycle, and no run of the group fails. Each is on the cycle of every
    /// failure of the group ([`CircularFailure::cycle`]).
    pub fn loading_group_cuts(
        &self,
        group: &CycleGroup,
        budget: &Budget,
    ) -> Answer<Vec<(u32, usize)>> {
        let counts = |site: &super::ImportSite| may_run_while_loading(site.timing);
        (self.cycle_cuts(&group.members, &group.cycle, counts, budget)).map(|cuts| {
            (cuts.into_iter())
                .map(|k| (group.cycle[k].from, group.cycle[k].site))
                .collect()
        })
    }

    /// The `from M import name` statements of the project that raise `ImportError` when a
    /// module of their import cycle group (the modules importing each other through the sites
    /// that may run while a module loads) is the first of the group imported, each with the
    /// modules whose import does that. Each module of each group, and each package holding one
    /// whose import loads the group ([`GroupRun::entries`]), is imported first in turn: its
    /// parent packages load first, then the module bodies run in order through their sites, as
    /// the module docs describe. All runs share `budget`; past it, no further run reports.
    /// `shared`: the modules whose name a file of another source root has too
    /// ([`crate::names_between_roots`]), which Python may load for them.
    pub fn circular_failures(
        &self,
        decls: &ProjectDecls,
        shared: &FxHashSet<u32>,
        budget: &Budget,
    ) -> Vec<CircularFailure> {
        let groups = self.loading_groups();
        if groups.is_empty() {
            return Vec::new();
        }
        let mut group_of: Vec<Option<u32>> = vec![None; self.module_count() as usize];
        for (g, group) in groups.iter().enumerate() {
            for &m in &group.members {
                group_of[m as usize] = Some(g as u32);
            }
        }
        let reach = Reach {
            graph: self,
            decls,
            shared,
            group_of: &group_of,
            any: groups.len(),
            not_plain: groups.len() + 1,
            code: groups.len() + 2,
            uncounted: groups.len() + 3,
            closure: Closure::new(),
            certain: Closure::new(),
            late: OnceCell::new(),
            special: RefCell::default(),
            special_loaded: Closure::new(),
            budget,
        };
        let mut found: BTreeMap<(u32, usize), CircularFailure> = BTreeMap::new();
        for (g, group) in groups.iter().enumerate() {
            let failing = self.failing_imports(decls, &group.members);
            if failing.is_empty() {
                continue;
            }
            let run = GroupRun {
                graph: self,
                reach: &reach,
                group: g as u32,
                members: &group.members,
                failing: &failing,
                before: Closure::new(),
            };
            for entry in run.entries() {
                let failure = run.entry(entry);
                if budget.spent() {
                    return found.into_values().collect();
                }
                if let Some(((module, site, from, chain), not_plain)) = failure {
                    let name = failing[&(module, site)].1;
                    let hops = chain.iter().flat_map(|hop| [hop.from, hop.to]);
                    let involved: Vec<u32> = hops.chain([entry]).collect();
                    let failure =
                        (found.entry((module, site))).or_insert_with(|| CircularFailure {
                            module,
                            site,
                            from,
                            name: name.to_owned(),
                            group: g as u32,
                            entries: Vec::new(),
                            chain,
                            involved: BTreeSet::new(),
                            not_plain: None,
                        });
                    failure.entries.push(entry);
                    failure.involved.extend(involved);
                    failure.not_plain = failure.not_plain.or(not_plain);
                }
            }
        }
        found.into_values().collect()
    }

    /// The sites of the modules of a group (`members`) that raise `ImportError` if
    /// they run while the module they import a name from is loading and has not bound it, with
    /// that module and the name: `from M import name` of a module `M` of the group other than
    /// their own, which takes the name from `M` itself (not a submodule `M.name`, which Python
    /// finds in `sys.modules` while it loads) and leaves the plain `ImportError` to its module
    /// ([`super::ImportSite::always_imports_leaving`]); `name` is no module attribute the
    /// import system binds (a dunder), the project has no module `M.name` (Python falls back to
    /// a submodule of that name once it is loaded), and no other module binds it
    /// ([`ProjectDecls::global_bound_elsewhere`]).
    fn failing_imports<'s>(
        &'s self,
        decls: &ProjectDecls,
        members: &[u32],
    ) -> FxHashMap<(u32, usize), (u32, &'s str)> {
        let mut out = FxHashMap::default();
        for &m in members {
            for (j, (site, target)) in self.sites(m).into_iter().flatten().enumerate() {
                let (Some((named, name)), Target::Module(ModuleRef::Project(from))) =
                    (site.name_taken(), target)
                else {
                    continue;
                };
                // Built once for every reader of the declarations: asks as production code.
                if *from != m
                    && members.binary_search(from).is_ok()
                    && site.always_imports_leaving(ImportFailure::AnyImportError)
                    && !(name.starts_with("__") && name.ends_with("__"))
                    && named == self.name(ModuleRef::Project(*from))
                    && decls.module(&format!("{named}.{name}")).is_none()
                    && !decls.global_bound_elsewhere(named, name, Asker::Production)
                {
                    out.insert((m, j), (*from, name));
                }
            }
        }
        out
    }

    /// The names under which code that loading any of the project modules `starts` runs may put
    /// a module no file of the project has ([`super::ModuleImports::modules_placed`]), in the
    /// modules [`Self::any_run`] visits that are package code (`packaged`). A module heki has no
    /// import facts of, such as a typing stub, is taken to put none.
    pub fn modules_placed(
        &self,
        starts: impl IntoIterator<Item = u32>,
        packaged: impl Fn(u32) -> bool,
        budget: &Budget,
    ) -> Answer<BTreeSet<&Named>> {
        let mut placed = BTreeSet::new();
        let walked = self.any_run(starts, budget, |m| {
            let facts = self.facts(m).filter(|_| packaged(m));
            placed.extend(facts.into_iter().flat_map(|f| &f.modules_placed));
            false
        });
        walked.map(|_| placed)
    }

    /// Whether `is` holds for a project module whose code loading any of the project modules
    /// `starts` may run: one of `starts`, or a module a site of one may load, at any time,
    /// through the project's modules. A site heki cannot name the module of may load any module
    /// of the project. A module below a project package that the project's files lack is taken to
    /// load nothing here: a circular run that may import one is not plain
    /// ([`CircularFailure::not_plain`]). One walk visits each module once, and all of them
    /// again past a site that may load any. Each module a site may load takes a step of `budget`
    /// (a site naming a package prefix may load every module under it), and past it the answer is
    /// open.
    pub(super) fn any_run(
        &self,
        starts: impl IntoIterator<Item = u32>,
        budget: &Budget,
        mut is: impl FnMut(u32) -> bool,
    ) -> Answer<bool> {
        let mut seen = vec![false; self.module_count() as usize];
        let mut stack: Vec<u32> = Vec::new();
        let mut enter = |m: u32, stack: &mut Vec<u32>| {
            if !std::mem::replace(&mut seen[m as usize], true) {
                stack.push(m);
            }
        };
        for m in starts {
            enter(m, &mut stack);
        }
        let mut loads = Vec::new();
        while let Some(m) = stack.pop() {
            if is(m) {
                return Answer::Known(true);
            }
            for (j, (site, _)) in self.sites(m).into_iter().flatten().enumerate() {
                // An import only for type checking never runs.
                if !(may_run_while_loading(site.timing) || may_run_later(site)) {
                    continue;
                }
                loads.clear();
                self.may_load(m, j, &mut loads);
                if !budget.take(1 + loads.len()) {
                    return Answer::Open;
                }
                for &load in &loads {
                    match load {
                        Load::Module(w) => enter(w, &mut stack),
                        Load::Any => {
                            let any = (0..self.module_count()).any(&mut is);
                            return Answer::Known(any);
                        }
                    }
                }
            }
        }
        Answer::Known(false)
    }

    pub fn place(&self, hop: &ImportHop) -> Place {
        (hop.site, self.name(ModuleRef::Project(hop.to)).len())
    }

    /// By project module, the first place where its load, or that of a module `enters` takes, may
    /// meet an import the project refuses to miss: one, run at any time, that a handler may do more
    /// with than let the code go on ([`super::ImportSite::answered`]), that is lazy (a handler may
    /// be around its reads), or whose module heki cannot tell; or code that may refuse one
    /// ([`super::ModuleImports::refuses_before`]). With `lacks`, where the load surely
    /// ends without the modules `lacks` takes: at an import always run that is raised again. Past
    /// `budget`, any import may be the first, and none surely is.
    pub fn first_refusals(
        &self,
        budget: &Budget,
        enters: impl Fn(u32) -> bool,
        lacks: Option<&dyn Fn(ModuleRef) -> bool>,
    ) -> Vec<Option<Place>> {
        let surely = lacks.is_some();
        // The modules the imports of a module load, in order; no module is a refusal.
        let steps = |m: u32| {
            let sites = self.sites(m).into_iter().flatten().enumerate();
            budget.take(sites.clone().count());
            let mut steps = Vec::new();
            for (j, (site, target)) in sites {
                let refuses = match (lacks, target) {
                    _ if site.under_renamed_flag && !surely => true,
                    _ if site.timing == Answer::Known(Timing::TypeChecking) => continue,
                    (Some(_), _) if site.lazy || !site.loads_while_its_module_loads() => continue,
                    (Some(lacks), _) => site.raised_again && target.certain().is_some_and(lacks),
                    _ if site.answered || site.lazy || site.timing.is_open() => true,
                    _ if site.form == ImportForm::Star => true,
                    (_, Target::Module(_)) => false,
                    // The packages above the module load first, and may be no hop.
                    (_, Target::Missing(name)) => {
                        let above = name
                            .rsplit_once('.')
                            .and_then(|(above, _)| self.module(above));
                        above.is_none_or(|p| !self.holds(ModuleRef::Project(p), m))
                    }
                    _ => target.certain().is_none_or(|m| m.project().is_some()),
                };
                let hops = self.hops(m, j).into_iter().filter(|hop| enters(hop.to));
                steps.extend(hops.map(|hop| (self.place(&hop), Some(hop.to))));
                steps.extend(refuses.then_some(((j, usize::MAX), None)));
            }
            let own = self.facts(m).filter(|_| !surely);
            let before = own.and_then(|facts| facts.refuses_before);
            steps.extend(before.map(|site| ((site as usize, 0), None)));
            steps
        };
        let closure = Closure::new();
        let refused = |m| {
            // A module without import facts may import anything.
            let own = |m: Option<u32>| m.is_none_or(|m| !surely && self.sites(m).is_none());
            let next = |m: Option<u32>, out: &mut Vec<_>| {
                out.extend(m.into_iter().flat_map(steps).map(|(_, to)| to));
            };
            (closure.ask(budget, m, own, next)).open_means(Rc::new(!surely))
        };
        let first = |m: u32| {
            let own = refused(Some(m));
            // A module importing this one in turn may be loading already, and not at its refusal.
            let ends = |met: Rc<bool>| *met && !(surely && Rc::ptr_eq(&met, &own));
            let met = steps(m).into_iter().filter(|(_, to)| ends(refused(*to)));
            met.map(|(place, _)| place).min()
        };
        (0..self.module_count()).map(first).collect()
    }

    /// Into `out`, what site `j` of the project module `m` may load anew ([`Load`]): the project
    /// modules its target may be, each after its parent packages, but `m` and the packages
    /// holding it, which loaded before `m` ran. Any module when heki cannot name the target, and
    /// nothing for one the project's files lack below a project package.
    fn may_load(&self, m: u32, j: usize, out: &mut Vec<Load>) {
        let (_, target) = self.sites(m).expect("a module with sites").at(j);
        self.target_loads(m, target, out);
    }

    fn target_loads(&self, m: u32, target: &Target, out: &mut Vec<Load>) {
        match target {
            Target::Module(t) => self.named_loads(m, self.name(*t), out),
            Target::PackageOrSubmodule { package, submodule } => {
                self.named_loads(m, self.name(*package), out);
                self.named_loads(m, submodule, out);
            }
            Target::AnyOf(targets) => {
                for t in targets {
                    self.target_loads(m, t, out);
                }
            }
            Target::Under(head) => {
                self.named_loads(m, head.trim_end_matches('.'), out);
                let modules = self.modules.names();
                let start = modules.partition_point(|n| n.as_str() < head.as_str());
                let under = (modules[start..].iter())
                    .take_while(|n| n.starts_with(head.as_str()))
                    .count();
                out.extend(
                    (start..start + under)
                        .map(|i| i as u32)
                        .filter(|&i| !self.holds(ModuleRef::Project(i), m))
                        .map(Load::Module),
                );
            }
            // The import of a module the project lacks runs its parent packages first.
            Target::Missing(name) => self.named_loads(m, name, out),
            Target::Open => out.push(Load::Any),
        }
    }

    /// Into `out`, the project's module `name` and its parent packages, but `m` and the
    /// packages holding it.
    fn named_loads(&self, m: u32, name: &str, out: &mut Vec<Load>) {
        let prefixes = name.match_indices('.').map(|(i, _)| &name[..i]);
        out.extend(
            (prefixes.chain([name]))
                .filter_map(|n| self.module(n))
                .filter(|&w| !self.holds(ModuleRef::Project(w), m))
                .map(Load::Module),
        );
    }
}

/// What loading each project module may load while it loads ([`Reach::of`]), through every
/// site that may run then, of any certainty, joined over the modules it reaches: bit `g` for a
/// module of group `g`, `any` when heki cannot name a module one may load, `not_plain` when one
/// of them, itself included, may do more at its imports than plain steps
/// ([`Reach::first_special`]), `code` when one runs code in its body
/// ([`super::ModuleImports::code_before`]), and `uncounted` when one may load a module through no
/// hop ([`ImportGraph::hops`]: a site heki cannot name one module of, or the submodule a `from`
/// import may be). And what it certainly loads ([`Reach::certainly`]).
struct Reach<'r, 'i> {
    graph: &'r ImportGraph<'i>,
    decls: &'r ProjectDecls,
    shared: &'r FxHashSet<u32>,
    group_of: &'r [Option<u32>],
    any: usize,
    not_plain: usize,
    code: usize,
    uncounted: usize,
    closure: Closure<u32, BitSet>,
    /// [`Reach::certainly`]'s.
    certain: Closure<u32, BitSet>,
    /// [`Reach::loaded_later`], made at the first question.
    late: OnceCell<BitSet>,
    /// [`Reach::first_special`] by module.
    special: RefCell<FxHashMap<u32, Option<usize>>>,
    /// [`Reach::special_module`]'s.
    special_loaded: Closure<u32, Greatest<u32>>,
    budget: &'r Budget,
}

impl Reach<'_, '_> {
    /// The first site of the body of `m` whose import may do more than a plain step
    /// ([`Self::is_plain`]): site 0 when the module itself makes it so, by an import that may
    /// be lazy, which a read of its name in any module runs, or by what an import of it finds
    /// ([`ProjectDecls::imports_plainly`], or a module of another source root).
    fn first_special(&self, m: u32) -> Option<usize> {
        let find = || {
            let mut sites = self.graph.sites(m).into_iter().flatten();
            let module = self.graph.name(ModuleRef::Project(m));
            let lazy = |site: &super::ImportSite| site.lazy || site.timing == Answer::Open;
            if sites.clone().any(|(site, _)| lazy(site))
                || !self.decls.imports_plainly(module)
                || self.shared.contains(&m)
            {
                return Some(0);
            }
            sites.position(|(site, target)| {
                let runs = may_run_while_loading(site.timing) || site.under_renamed_flag;
                runs && !self.is_plain(site, target)
            })
        };
        *self.special.borrow_mut().entry(m).or_insert_with(find)
    }

    /// Whether the import loads the one module heki names, after its parent packages, and
    /// nothing else: an `import` statement, or a `from` import that loads no other module for the
    /// name it takes ([`ProjectDecls::gives_plainly`]). A name Python may mangle is another
    /// module's than the one heki reads ([`writes_private_name`]). A module the project's files
    /// lack below a directory of theirs is no library, but may be a compiled one of the project.
    fn is_plain(&self, site: &super::ImportSite, target: &Target) -> bool {
        let Some(written) = site.named_module() else {
            return false;
        };
        let loads_one = match target {
            Target::Module(ModuleRef::Project(_)) => (site.name_taken())
                .is_none_or(|(package, name)| self.decls.gives_plainly(package, name)),
            _ => {
                let top = written.split('.').next().unwrap_or_default();
                (target.certain()).is_some_and(|m| m.project().is_none())
                    && !self.decls.holds_name(top)
            }
        };
        loads_one
            && matches!(site.form, ImportForm::Import | ImportForm::From(_))
            && !site.under_renamed_flag
            && !writes_private_name(site, written)
    }

    /// The groups of the modules loading `m` loads whenever it loads (bit `g`), through the
    /// sites that run on every path through a module body, outside lazy imports, whether or
    /// not a handler may take what they raise.
    fn certainly(&self, m: u32) -> Answer<Rc<BitSet>> {
        let graph = self.graph;
        self.certain.ask(
            self.budget,
            m,
            |m| {
                let mut bits = BitSet::new();
                if let Some(g) = self.group_of[m as usize] {
                    bits.insert(g as usize);
                }
                bits
            },
            |m, out| {
                for (j, (site, target)) in graph.sites(m).into_iter().flatten().enumerate() {
                    if always_loads(site, target) {
                        out.extend(graph.hops(m, j).iter().map(|hop| hop.to));
                    }
                }
            },
        )
    }

    fn of(&self, m: u32) -> Answer<Rc<BitSet>> {
        self.closure.ask(
            self.budget,
            m,
            |m| self.own(m),
            |m, out| self.loads_while_loading(m, out),
        )
    }

    /// Into `out`, the modules the sites of `m` that may run while it loads may load
    /// ([`ImportGraph::may_load`]).
    fn loads_while_loading(&self, m: u32, out: &mut Vec<u32>) {
        let mut loads = Vec::new();
        for (j, (site, _)) in self.graph.sites(m).into_iter().flatten().enumerate() {
            if may_run_while_loading(site.timing) {
                self.graph.may_load(m, j, &mut loads);
            }
        }
        out.extend(loads.into_iter().filter_map(|load| match load {
            Load::Module(w) => Some(w),
            Load::Any => None,
        }));
    }

    /// A module that does more than plain steps among `m` and those loading it may load.
    fn special_module(&self, m: u32) -> u32 {
        let own = |m| Greatest(self.first_special(m).map(|_| m));
        let next = |m, out: &mut Vec<u32>| self.loads_while_loading(m, out);
        let found = self.special_loaded.ask(self.budget, m, own, next);
        found.map(|found| found.0).open_means(None).unwrap_or(m)
    }

    fn own(&self, m: u32) -> BitSet {
        self.own_before(m, usize::MAX)
    }

    /// [`Self::own`] of the part of the body of `m` before its site `end`: its group, and what
    /// that code and the sites before `end` may load.
    fn own_before(&self, m: u32, end: usize) -> BitSet {
        let mut bits = BitSet::new();
        if let Some(g) = self.group_of[m as usize] {
            bits.insert(g as usize);
        }
        let Some(facts) = self.graph.facts(m) else {
            // A module heki has no import facts of may do anything.
            bits.insert(self.any);
            bits.insert(self.code);
            return bits;
        };
        if facts.runs_code_before(end) {
            bits.insert(self.code);
        }
        if self.first_special(m).is_some_and(|site| site < end) {
            bits.insert(self.not_plain);
        }
        let mut loads = Vec::new();
        let sites = self.graph.sites(m).into_iter().flatten().enumerate();
        for (j, (site, target)) in sites.take(end) {
            if !may_run_while_loading(site.timing) {
                continue;
            }
            loads.clear();
            self.graph.may_load(m, j, &mut loads);
            let hops = match target.certain() {
                Some(_) => self.graph.hops(m, j),
                None => Vec::new(),
            };
            for load in &loads {
                match *load {
                    Load::Any => {
                        bits.insert(self.any);
                    }
                    Load::Module(w) if !hops.iter().any(|hop| hop.to == w) => {
                        bits.insert(self.uncounted);
                    }
                    Load::Module(_) => {}
                }
            }
        }
        bits
    }

    /// What the sites that may run after their module body has passed them (in a function, or
    /// a lazy import) may load, joined: the groups of the modules they may load, and of what
    /// loading those may load, `any`, and `not_plain`. Code that runs while a group's modules
    /// load may call such a function. What loading a module may load, past the budget, is any
    /// module.
    fn loaded_later(&self) -> BitSet {
        let mut anything = BitSet::new();
        anything.insert(self.any);
        let anything = Rc::new(anything);
        let mut late = BitSet::new();
        let mut loads = Vec::new();
        for m in 0..self.graph.module_count() {
            for (j, (site, target)) in self.graph.sites(m).into_iter().flatten().enumerate() {
                let in_function = &*site.qualname != "<module>";
                if !(may_run_later(site) || site.under_renamed_flag && in_function) {
                    continue;
                }
                if !self.is_plain(site, target) {
                    late.insert(self.not_plain);
                }
                loads.clear();
                self.graph.may_load(m, j, &mut loads);
                for load in &loads {
                    let bits = match *load {
                        Load::Module(w) => self.of(w).open_means(Rc::clone(&anything)),
                        Load::Any => Rc::clone(&anything),
                    };
                    // The groups, `any`, and `not_plain`.
                    for bit in bits.iter().filter(|&b| b <= self.not_plain) {
                        late.insert(bit);
                    }
                }
            }
        }
        late
    }
}

/// The state of a module the run has entered. A module of the group it has not entered has not
/// loaded; one outside the group may have loaded before the entry was imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Running its body, at its site `at` (where it is paused while the site imports).
    Loading {
        at: usize,
    },
    Loaded,
}

/// A module body a run is in, and where.
struct Frame {
    m: u32,
    site: usize,
    /// The hops of the site at `site` and the next one to take, while it takes them.
    hops: Option<(Vec<ImportHop>, usize)>,
    /// The hop that started the module's load; `None` for one the entry's import starts.
    via: Option<ImportHop>,
}

/// A failing import: its module and site, the module it takes the name from, and the hops
/// leading to it.
type Failing = (u32, usize, u32, Vec<ImportHop>);

/// What a run of a module body establishes ([`GroupRun::load`]).
enum Step {
    Loaded,
    Fails(Failing),
    /// Nothing further: what happens next is not established.
    Stops,
}

/// What a run does with a module its import enters ([`GroupRun::entered`]).
enum Enter {
    /// Nothing: it has loaded, or it is loading and the import takes it as it is.
    Pass,
    /// Its body runs now.
    Run,
    Stops,
}

/// The runs of the entries of one group, through what [`Reach`] says loading a module may load.
struct GroupRun<'r, 'i> {
    graph: &'r ImportGraph<'i>,
    reach: &'r Reach<'r, 'i>,
    group: u32,
    members: &'r [u32],
    /// [`ImportGraph::failing_imports`] of the group.
    failing: &'r FxHashMap<(u32, usize), (u32, &'r str)>,
    /// [`Self::before_group`]'s.
    before: Closure<u32, BitSet>,
}

impl<'r, 'i> GroupRun<'r, 'i> {
    fn is_member(&self, m: u32) -> bool {
        self.members.binary_search(&m).is_ok()
    }

    /// The modules imported first in turn, ascending: the members, and the packages holding one
    /// outside the group whose import runs into the group whenever no module of it has loaded
    /// ([`Self::not_loaded_yet`]: `pkg/__init__.py` importing `pkg.core`).
    fn entries(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self.members.to_vec();
        for &m in self.members {
            let parents = self.graph.parents(ModuleRef::Project(m));
            out.extend(
                (parents.into_iter().filter_map(ModuleRef::project))
                    .filter(|&p| !self.is_member(p) && self.not_loaded_yet(p)),
            );
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether loading `w`, a module outside the group whose load may or may not run (it may
    /// have loaded before), may load a module of the group.
    fn may_disturb(&self, w: u32) -> bool {
        let disturbs =
            |bits: Rc<BitSet>| bits.contains(self.group as usize) || bits.contains(self.reach.any);
        self.reach.of(w).map(disturbs).open_means(true)
    }

    /// Whether `w`, a module outside the group, has not loaded when the entry is imported,
    /// whatever ran before: its load imports a module of the group whenever it runs, so it has
    /// not run whole (no module of the group is imported before the entry), and it cannot be
    /// paused at an import that leads to the entry, since every way from the imports it may run
    /// before it loads a module of the group ([`Self::before_group`]) to the group is an import
    /// of a module body (none `uncounted`, none `any`; [`Self::plainness`] asks for those of
    /// functions and lazy imports), which would put it in the group.
    fn not_loaded_yet(&self, w: u32) -> bool {
        let unloaded = |(may, must): (Rc<BitSet>, Rc<BitSet>)| {
            !may.contains(self.reach.any)
                && !may.contains(self.reach.uncounted)
                && must.contains(self.group as usize)
        };
        (self.before_group(w).zip(self.reach.certainly(w)))
            .map(unloaded)
            .open_means(false)
    }

    /// What loading `w`, a module outside the group, may load before it loads a module of the
    /// group, as [`Reach::of`] says: what its body may load before [`Self::group_entry`], then
    /// the parent packages that site loads before the module of the group, and the same of each
    /// module outside the group they may load. A module paused at a later site has loaded one.
    fn before_group(&self, w: u32) -> Answer<Rc<BitSet>> {
        let reach = self.reach;
        let group = self.group as usize;
        let end = |entry: &Option<(usize, Vec<u32>)>| entry.as_ref().map_or(usize::MAX, |e| e.0);
        // What a module that loads no module of the group may load, it may load before one.
        let loads_group = |m| reach.of(m).map(|all| all.contains(group)).open_means(true);
        let own = |m| match reach.of(m) {
            Answer::Known(all) if !all.contains(group) => BitSet::clone(&all),
            _ => reach.own_before(m, end(&self.group_entry(m))),
        };
        let next = |m, out: &mut Vec<u32>| {
            if !loads_group(m) {
                return;
            }
            let entry = self.group_entry(m);
            let mut loads = Vec::new();
            let sites = self.graph.sites(m).into_iter().flatten().enumerate();
            for (j, (site, _)) in sites.take(end(&entry)) {
                if may_run_while_loading(site.timing) {
                    self.graph.may_load(m, j, &mut loads);
                }
            }
            out.extend(loads.into_iter().filter_map(|load| match load {
                Load::Module(w) if !self.is_member(w) => Some(w),
                _ => None,
            }));
            out.extend(entry.into_iter().flat_map(|(_, parents)| parents));
        };
        self.before.ask(reach.budget, w, own, next)
    }

    /// The first site of the body of the module `m`, outside the group, that loads a module of
    /// the group whenever the body passes it ([`always_loads`]), and the modules its hops enter
    /// before that one: the parent packages Python loads first.
    fn group_entry(&self, m: u32) -> Option<(usize, Vec<u32>)> {
        let sites = self.graph.sites(m).into_iter().flatten().enumerate();
        sites
            .filter(|(_, (site, target))| always_loads(site, target))
            .find_map(|(j, _)| {
                let hops = self.graph.hops(m, j);
                let enters = hops.iter().position(|hop| self.is_member(hop.to))?;
                Some((j, hops[..enters].iter().map(|hop| hop.to).collect()))
            })
    }

    /// What an import that runs here does with the module `w` it enters, in `state`.
    fn entered(&self, w: u32, state: &mut FxHashMap<u32, State>) -> Enter {
        let member = self.is_member(w);
        match state.get(&w).copied() {
            Some(_) => Enter::Pass,
            None if member => Enter::Run,
            None if !self.may_disturb(w) => {
                state.insert(w, State::Loaded);
                Enter::Pass
            }
            None if self.not_loaded_yet(w) => Enter::Run,
            None => Enter::Stops,
        }
    }

    /// Whether what site `j` of `m` may load may change what the run establishes: a module of the
    /// group that has not loaded yet, a module outside it that may disturb the group and that
    /// the run has not loaded ([`Self::may_disturb`]), or any module.
    fn disturbs(&self, m: u32, j: usize, state: &mut FxHashMap<u32, State>) -> bool {
        let mut loads = Vec::new();
        self.graph.may_load(m, j, &mut loads);
        loads.into_iter().any(|load| match load {
            Load::Any => true,
            Load::Module(w) => !matches!(self.entered(w, state), Enter::Pass),
        })
    }

    /// What the run that `state` leaves at a failure did besides the loads it follows: nothing is
    /// established when code ran and may have called a function that loads a module of the group
    /// ([`Reach::late`]). Else a module that did more than plain steps, whose handlers may raise
    /// another exception for the failure ([`super::ImportSite::answered`]), or that ran code while
    /// some function of the project may do more, if there is one.
    fn plainness(&self, state: &FxHashMap<u32, State>) -> Option<Option<u32>> {
        let reach = self.reach;
        let late = reach.late.get_or_init(|| reach.loaded_later());
        let late_loads = late.contains(self.group as usize) || late.contains(reach.any);
        let mut not_plain = None;
        for (&m, &state) in state {
            let up_to = |at| {
                let code = |facts: &super::ModuleImports| facts.runs_code_before(at);
                let special = reach.first_special(m).is_some_and(|site| site <= at);
                (self.graph.facts(m).is_none_or(code), special)
            };
            let (code, special) = match state {
                // At an import of the chain, or the statement.
                State::Loading { at } => {
                    let sites = self.graph.sites(m).expect("a paused module has sites");
                    let (code, special) = up_to(at);
                    (code, special || sites.at(at).0.answered)
                }
                State::Loaded if self.is_member(m) => up_to(usize::MAX),
                // The run follows none of what a module outside the group loads.
                State::Loaded => (reach.of(m))
                    .map(|bits| (bits.contains(reach.code), bits.contains(reach.not_plain)))
                    .open_means((true, true)),
            };
            // A function may have loaded a module outside the group before, too.
            if late_loads && (code || !self.is_member(m) && self.may_disturb(m)) {
                return None;
            }
            let more = special || code && late.contains(reach.not_plain);
            if more && not_plain.is_none_or(|(least, _)| m < least) {
                not_plain = Some((m, special));
            }
        }
        Some(not_plain.map(|(m, special)| {
            let loads = special && !self.is_member(m);
            if loads { reach.special_module(m) } else { m }
        }))
    }

    /// The failing import, its module and site, the module the name comes from, and the hops
    /// leading to it, when `entry` is imported before any module of the group, with
    /// what [`Self::plainness`] says of the run.
    fn entry(&self, entry: u32) -> Option<(Failing, Option<u32>)> {
        let mut state: FxHashMap<u32, State> = FxHashMap::default();
        let parents = self.graph.parents(ModuleRef::Project(entry));
        let roots = (parents.into_iter().filter_map(ModuleRef::project)).chain([entry]);
        for root in roots {
            match self.entered(root, &mut state) {
                Enter::Pass => continue,
                Enter::Stops => return None,
                Enter::Run => {}
            }
            match self.load(root, &mut state) {
                Step::Loaded => {}
                Step::Fails(failing) => {
                    return Some(failing).zip(self.plainness(&state));
                }
                Step::Stops => return None,
            }
        }
        None
    }

    /// Run the body of `root`, which has not loaded yet, with the loads its sites start, until
    /// it has loaded, a `from` import fails, or what happens next is not established.
    fn load(&self, root: u32, state: &mut FxHashMap<u32, State>) -> Step {
        let graph = self.graph;
        let start = |m, via| Frame {
            m,
            site: 0,
            hops: None,
            via,
        };
        let mut frames = vec![start(root, None)];
        state.insert(root, State::Loading { at: 0 });
        while let Some(frame) = frames.last_mut() {
            let m = frame.m;
            let sites = graph.sites(m).expect("a module the run enters has sites");
            let j = frame.site;
            if let Some((hops, next)) = &mut frame.hops {
                let Some(&hop) = hops.get(*next) else {
                    // The modules of its hops have loaded; a submodule a `from` import may
                    // take loads after them.
                    if self.disturbs(m, j, state) {
                        return Step::Stops;
                    }
                    frame.hops = None;
                    frame.site += 1;
                    continue;
                };
                *next += 1;
                let w = hop.to;
                if let Some(&State::Loading { at }) = state.get(&w)
                    && !hop.parent
                    && let Some(&(from, name)) = self.failing.get(&(m, j))
                    && from == w
                    && graph
                        .facts(from)
                        .is_some_and(|f| !f.may_bind_before(name, at))
                {
                    let chain = frames.iter().filter_map(|f| f.via).collect();
                    return Step::Fails((m, j, from, chain));
                }
                match self.entered(w, state) {
                    Enter::Pass => {}
                    Enter::Stops => return Step::Stops,
                    Enter::Run => {
                        state.insert(w, State::Loading { at: 0 });
                        frames.push(start(w, Some(hop)));
                    }
                }
                continue;
            }
            if j == sites.count() {
                state.insert(m, State::Loaded);
                frames.pop();
                continue;
            }
            if !self.reach.budget.take(1) {
                return Step::Stops;
            }
            state.insert(m, State::Loading { at: j });
            let (site, target) = sites.at(j);
            if !may_run_while_loading(site.timing) {
                frame.site += 1;
                continue;
            }
            // A hop the run follows leaves a plain `ImportError` raised below it to its module,
            // as the failing import's own site does.
            if site.always_imports_leaving(ImportFailure::AnyImportError)
                && target.certain().is_some()
            {
                frame.hops = Some((graph.hops(m, j), 0));
                continue;
            }
            // An import that may not run, or whose module heki cannot name: whatever it may
            // load.
            if self.disturbs(m, j, state) {
                return Step::Stops;
            }
            if (target.failure()).is_some_and(|failure| site.always_imports_leaving(failure)) {
                // The import raises whenever it runs, and no handler takes it: nothing after
                // it runs.
                return Step::Stops;
            }
            frame.site += 1;
        }
        Step::Loaded
    }
}
