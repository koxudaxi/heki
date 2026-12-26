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
//! The runs take for granted what heki cannot tell of the names an import finds and of what it
//! loads besides ([`Assumption`]), then run each failing entry again without: a failure such a
//! run does not reach rests on the assumption ([`CircularFailure::assumes`]).

use super::{
    CycleGroup, ImportFailure, ImportForm, ImportGraph, ImportHop, ModuleRef, Named, Target, Timing,
};
use crate::resolver::{Asker, ProjectDecls};
use heki_ir::walk::{Answer, BitSet, Budget, Closure};
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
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
    /// What the failure of some entry rests on that heki cannot tell.
    pub assumes: BTreeSet<Assumption>,
}

/// What the runs of [`ImportGraph::circular_failures`] take for granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Assumption {
    /// A module below a project package that the project's files lack loads nothing, when an
    /// import may load one (`import pkg._speedups`, `from pkg import _speedups`, an import by a
    /// name under a package): Python finds it in no file heki reads (a compiled extension, a
    /// module the build generates), or not at all.
    UnseenLoadsNothing,
    /// `from pkg import name` takes the submodule `pkg.name` where the package may give the name
    /// otherwise ([`ProjectDecls::may_give_another`]).
    TakesTheSubmodule,
    /// The names an import reads load nothing: neither the submodules a star import of a package
    /// makes Python load ([`ProjectDecls::star_loads`]), nor a module's `__getattr__`
    /// ([`ProjectDecls::may_load_by_hook`]).
    NamesLoadNothing,
    /// No directory of the name is in the package the failing import takes the name from: a
    /// directory without Python files is a module to Python, and heki does not look for one.
    NoDirectory,
}

impl Assumption {
    /// Those a run may do without.
    const OF_RUNS: [Self; 3] = [
        Self::UnseenLoadsNothing,
        Self::TakesTheSubmodule,
        Self::NamesLoadNothing,
    ];
}

/// What a site may load anew ([`ImportGraph::may_load`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    Module(u32),
    /// Any module: heki cannot name what the site imports.
    Any,
}

/// The assumptions a run does without, with the declarations that tell where each one counts.
#[derive(Clone, Copy, Default)]
struct Without<'d> {
    /// [`Assumption::UnseenLoadsNothing`].
    unseen: bool,
    /// [`Assumption::TakesTheSubmodule`].
    submodule: Option<&'d ProjectDecls>,
    /// [`Assumption::NamesLoadNothing`].
    names: Option<&'d ProjectDecls>,
}

impl<'d> Without<'d> {
    /// Without those of [`Assumption::OF_RUNS`] whose bit `set` holds.
    fn of(set: usize, decls: &'d ProjectDecls) -> Self {
        let holds = |a: Assumption| set & 1 << a as usize != 0;
        Self {
            unseen: holds(Assumption::UnseenLoadsNothing),
            submodule: holds(Assumption::TakesTheSubmodule).then_some(decls),
            names: holds(Assumption::NamesLoadNothing).then_some(decls),
        }
    }
}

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
    /// the module docs describe. Each failing entry is run again without the assumptions; one
    /// that does not fail then, without each of them, together with those before it that its
    /// failure does not rest on ([`CircularFailure::assumes`]).
    /// All runs share `budget`; past it, no further run reports.
    pub fn circular_failures(&self, decls: &ProjectDecls, budget: &Budget) -> Vec<CircularFailure> {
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
        let reach = |set| Reach {
            graph: self,
            group_of: &group_of,
            without: Without::of(set, decls),
            any: groups.len(),
            code: groups.len() + 1,
            uncounted: groups.len() + 2,
            closure: Closure::new(),
            certain: Closure::new(),
            late: OnceCell::new(),
            budget,
        };
        let reaches: Vec<Reach> = (0..1 << Assumption::OF_RUNS.len()).map(reach).collect();
        let mut found: BTreeMap<(u32, usize), CircularFailure> = BTreeMap::new();
        for (g, group) in groups.iter().enumerate() {
            let failing = self.failing_imports(decls, &group.members, &group_of);
            if failing.is_empty() {
                continue;
            }
            let new = |without: usize, late: bool| {
                GroupRun::new(&reaches[without], g as u32, &group.members, &failing, late)
            };
            // What the functions of the project may load ([`Reach::late`]) takes a walk of every
            // module, and only stops runs: a group no run of which fails without it needs none.
            let without_late = new(0, false);
            let mut entries = without_late.entries().into_iter();
            if entries.all(|entry| without_late.entry(entry).is_none()) {
                continue;
            }
            let runs: Vec<_> = reaches.iter().map(|_| OnceCell::new()).collect();
            let run = |without: usize| runs[without].get_or_init(|| new(without, true));
            for entry in run(0).entries() {
                let failure = run(0).entry(entry);
                if budget.spent() {
                    return found.into_values().collect();
                }
                if let Some((module, site, from, chain)) = failure {
                    let name = failing[&(module, site)].1;
                    let failure =
                        (found.entry((module, site))).or_insert_with(|| CircularFailure {
                            module,
                            site,
                            from,
                            name: name.to_owned(),
                            group: g as u32,
                            entries: Vec::new(),
                            chain,
                            assumes: (decls
                                .may_hold_submodules(self.name(ModuleRef::Project(from))))
                            .then_some(Assumption::NoDirectory)
                            .into_iter()
                            .collect(),
                        });
                    failure.entries.push(entry);
                    let fails = |without| run(without).entry(entry).is_some();
                    // Most failures rest on none of them.
                    if fails(reaches.len() - 1) {
                        continue;
                    }
                    let mut without = 0;
                    for assumption in Assumption::OF_RUNS {
                        let and_it = without | 1 << assumption as usize;
                        if fails(and_it) {
                            without = and_it;
                        } else {
                            failure.assumes.insert(assumption);
                        }
                    }
                }
            }
        }
        found.into_values().collect()
    }

    /// The sites of the modules of a group (`members`, `group_of`) that raise `ImportError` if
    /// they run while the module they import a name from is loading and has not bound it, with
    /// that module and the name: `from M import name` of a module `M` of the group other than
    /// their own, which takes the name from `M` itself (not a submodule `M.name`, which Python
    /// finds in `sys.modules` while it loads) and leaves the plain `ImportError` to its module
    /// ([`super::ImportSite::always_imports_leaving`]); `name` is no module attribute the
    /// import system binds (a dunder), the project has no module `M.name` (Python falls back to
    /// a submodule of that name once it is loaded), and no other module binds it, nor a
    /// `__getattr__` that may give it ([`ProjectDecls::global_bound_elsewhere`]).
    fn failing_imports<'s>(
        &'s self,
        decls: &ProjectDecls,
        members: &[u32],
        group_of: &[Option<u32>],
    ) -> FxHashMap<(u32, usize), (u32, &'s str)> {
        let mut out = FxHashMap::default();
        for &m in members {
            for (j, (site, target)) in self.sites(m).into_iter().flatten().enumerate() {
                let (ImportForm::From(name), Target::Module(ModuleRef::Project(from))) =
                    (&site.form, target)
                else {
                    continue;
                };
                if *from == m
                    || group_of[*from as usize] != group_of[m as usize]
                    || !site.always_imports_leaving(ImportFailure::AnyImportError)
                    || (name.starts_with("__") && name.ends_with("__"))
                {
                    continue;
                }
                let module = self.name(ModuleRef::Project(*from));
                let named = matches!(&site.modules, Answer::Known(named)
                    if matches!(&**named, [Named::Module(n)] if n == module));
                // Built once for every reader of the declarations: asks as production code.
                let stored = |name| decls.global_bound_elsewhere(module, name, Asker::Production);
                if named
                    && decls.module(&format!("{module}.{name}")).is_none()
                    && !stored(name)
                    && !stored("__getattr__")
                {
                    out.insert((m, j), (*from, &**name));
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
    /// of the project. The assumptions of the circular run hold here ([`Assumption`]): whether a
    /// failure rests on one is that run's question. One walk visits each module once, and all of
    /// them again past a site that may load any. Each module a site may load takes a step of
    /// `budget` (a site naming a package prefix may load every module under it), and past it the
    /// answer is open.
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
                self.may_load(m, j, Without::default(), &mut loads);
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

    /// Into `out`, what site `j` of the project module `m` may load anew ([`Load`]): the project
    /// modules its target may be, each after its parent packages, but `m` and the packages
    /// holding it, which loaded before `m` ran. Any module when heki cannot name the target, and
    /// what the site may load where the assumptions it does `without` do not hold.
    fn may_load(&self, m: u32, j: usize, without: Without<'_>, out: &mut Vec<Load>) {
        let (site, target) = self.sites(m).expect("a module with sites").at(j);
        self.target_loads(m, target, without.unseen, out);
        if let Some((decls, module)) = without.names.zip(self.read_module(site)) {
            let module = self.name(ModuleRef::Project(module));
            match &site.form {
                ImportForm::From(name) if decls.may_load_by_hook(module, name) => {
                    out.push(Load::Any)
                }
                ImportForm::Star => match decls.star_loads(module) {
                    Some(submodules) => {
                        for submodule in &submodules {
                            self.named_loads(m, submodule, out);
                        }
                    }
                    None => out.push(Load::Any),
                },
                _ => {}
            }
        }
    }

    /// The project module an import statement names, whose names a `from` import reads.
    fn read_module(&self, site: &super::ImportSite) -> Option<u32> {
        match &site.modules {
            Answer::Known(named) => match &**named {
                [Named::Module(name)] => self.module(name),
                _ => None,
            },
            Answer::Open => None,
        }
    }

    /// Into `out`, what `target` of a site of `m` may load ([`Self::may_load`]), and any module
    /// with it when it may be one below a project package that the project's files lack, where
    /// such an `unseen` one may load any.
    fn target_loads(&self, m: u32, target: &Target, unseen: bool, out: &mut Vec<Load>) {
        match target {
            Target::Module(t) => self.named_loads(m, self.name(*t), out),
            Target::PackageOrSubmodule { package, submodule } => {
                self.named_loads(m, self.name(*package), out);
                self.named_loads(m, submodule, out);
                let project = matches!(package, ModuleRef::Project(_));
                if unseen && project && self.module(submodule).is_none() {
                    out.push(Load::Any);
                }
            }
            Target::AnyOf(targets) => {
                for t in targets {
                    self.target_loads(m, t, unseen, out);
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
                // The name the code builds may be one the project's files lack.
                let below_a_package =
                    (head.match_indices('.')).any(|(i, _)| self.module(&head[..i]).is_some());
                if below_a_package && unseen {
                    out.push(Load::Any);
                }
            }
            // The import of a module the project lacks runs its parent packages first.
            Target::Missing(name) => {
                self.named_loads(m, name, out);
                if !name.is_empty() && unseen {
                    out.push(Load::Any);
                }
            }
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
/// module of group `g`, `any` when heki cannot name a module one may load, `code` when one of
/// them, itself included, runs code in its body ([`super::ModuleImports::code_before`]), and
/// `uncounted` when one may load a module through no hop ([`ImportGraph::hops`]: a site heki
/// cannot name one module of, or the submodule a `from` import may be). And what it certainly
/// loads ([`Reach::certainly`]).
struct Reach<'r, 'i> {
    graph: &'r ImportGraph<'i>,
    group_of: &'r [Option<u32>],
    without: Without<'r>,
    any: usize,
    code: usize,
    uncounted: usize,
    closure: Closure<u32, BitSet>,
    /// [`Reach::certainly`]'s.
    certain: Closure<u32, BitSet>,
    /// [`Reach::late`], made at the first question.
    late: OnceCell<BitSet>,
    budget: &'r Budget,
}

impl Reach<'_, '_> {
    /// The hops of site `j` of `m` ([`ImportGraph::hops`]), but the one into the submodule a
    /// `from` import of a package may not load ([`Assumption::TakesTheSubmodule`]), or only
    /// after what the package's `__getattr__` does ([`Assumption::NamesLoadNothing`]).
    fn hops(&self, m: u32, j: usize) -> Vec<ImportHop> {
        let graph = self.graph;
        let mut hops = graph.hops(m, j);
        let (site, target) = graph.sites(m).expect("hops are of a module's sites").at(j);
        if let (ImportForm::From(name), Target::Module(taken)) = (&site.form, target)
            && let Some(package) = graph.read_module(site).map(ModuleRef::Project)
            && *taken != package
        {
            let package = graph.name(package);
            let Without {
                submodule, names, ..
            } = self.without;
            if submodule.is_some_and(|decls| decls.may_give_another(package, name))
                || names.is_some_and(|decls| decls.may_load_by_hook(package, name))
            {
                hops.retain(|hop| hop.parent);
            }
        }
        hops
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
                        out.extend(self.hops(m, j).iter().map(|hop| hop.to));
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
            |m, out| {
                out.extend(
                    self.loads_while_loading(m)
                        .into_iter()
                        .filter_map(|l| match l {
                            Load::Module(w) => Some(w),
                            Load::Any => None,
                        }),
                )
            },
        )
    }

    /// What the sites of `m` that may run while it loads may load ([`ImportGraph::may_load`]).
    fn loads_while_loading(&self, m: u32) -> Vec<Load> {
        let mut out = Vec::new();
        for (j, (site, _)) in self.graph.sites(m).into_iter().flatten().enumerate() {
            if may_run_while_loading(site.timing) {
                self.graph.may_load(m, j, self.without, &mut out);
            }
        }
        out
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
        let mut loads = Vec::new();
        let sites = self.graph.sites(m).into_iter().flatten().enumerate();
        for (j, (site, target)) in sites.take(end) {
            if !may_run_while_loading(site.timing) {
                continue;
            }
            loads.clear();
            self.graph.may_load(m, j, self.without, &mut loads);
            let hops = match target.certain() {
                Some(_) => self.hops(m, j),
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

    /// Whether some function or lazy import of the project may load a module of group `g`
    /// ([`Self::late`]).
    fn late_loads(&self, g: u32) -> bool {
        let late = self.late.get_or_init(|| self.late());
        late.contains(g as usize) || late.contains(self.any)
    }

    /// What the sites that may run after their module body has passed them (in a function, or
    /// a lazy import) may load, joined: the groups of the modules they may load, and of what
    /// loading those may load, and `any`. Code that runs while a group's modules load may call
    /// such a function. What loading a module may load, past the budget, is any module.
    fn late(&self) -> BitSet {
        let mut anything = BitSet::new();
        anything.insert(self.any);
        let anything = Rc::new(anything);
        let mut late = BitSet::new();
        let mut loads = Vec::new();
        for m in 0..self.graph.module_count() {
            for (j, (site, _)) in self.graph.sites(m).into_iter().flatten().enumerate() {
                if !may_run_later(site) {
                    continue;
                }
                loads.clear();
                self.graph.may_load(m, j, self.without, &mut loads);
                for load in &loads {
                    let bits = match *load {
                        Load::Module(w) => self.of(w).open_means(Rc::clone(&anything)),
                        Load::Any => Rc::clone(&anything),
                    };
                    // The groups, and `any`.
                    for bit in bits.iter().filter(|&b| b <= self.any) {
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

/// What a run of a module body establishes ([`GroupRun::load`]).
enum Step {
    Loaded,
    /// A failing import: its module and site, the module it takes the name from, and the hops
    /// leading to it.
    Fails(u32, usize, u32, Vec<ImportHop>),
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
    budget: &'r Budget,
    group: u32,
    members: &'r [u32],
    /// Some function or lazy import of the project may load a module of the group
    /// ([`Reach::late`]), where the run asks: code a module body runs may call it.
    late_loads: bool,
    /// [`ImportGraph::failing_imports`] of the group.
    failing: &'r FxHashMap<(u32, usize), (u32, &'r str)>,
    /// [`Self::before_group`]'s.
    before: Closure<u32, BitSet>,
}

impl<'r, 'i> GroupRun<'r, 'i> {
    fn new(
        reach: &'r Reach<'r, 'i>,
        group: u32,
        members: &'r [u32],
        failing: &'r FxHashMap<(u32, usize), (u32, &'r str)>,
        late: bool,
    ) -> Self {
        Self {
            graph: reach.graph,
            reach,
            budget: reach.budget,
            group,
            members,
            late_loads: late && reach.late_loads(group),
            failing,
            before: Closure::new(),
        }
    }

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
    /// have loaded before), may load a module of the group, or run code while some function may
    /// load one.
    fn may_disturb(&self, w: u32) -> bool {
        let disturbs = |bits: Rc<BitSet>| {
            bits.contains(self.group as usize)
                || bits.contains(self.reach.any)
                || (self.late_loads && bits.contains(self.reach.code))
        };
        self.reach.of(w).map(disturbs).open_means(true)
    }

    /// Whether `w`, a module outside the group, has not loaded when the entry is imported,
    /// whatever ran before: its load imports a module of the group whenever it runs, so it has
    /// not run whole (no module of the group is imported before the entry), and it cannot be
    /// paused at an import that leads to the entry, since every way from the imports it may run
    /// before it loads a module of the group ([`Self::before_group`]) to the group is an import
    /// of a module body (none `uncounted`, none `any`, and no function or lazy import may load
    /// the group), which would put it in the group.
    fn not_loaded_yet(&self, w: u32) -> bool {
        let unloaded = |(may, must): (Rc<BitSet>, Rc<BitSet>)| {
            !self.late_loads
                && !may.contains(self.reach.any)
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
                    self.graph.may_load(m, j, reach.without, &mut loads);
                }
            }
            out.extend(loads.into_iter().filter_map(|load| match load {
                Load::Module(w) if !self.is_member(w) => Some(w),
                _ => None,
            }));
            out.extend(entry.into_iter().flat_map(|(_, parents)| parents));
        };
        self.before.ask(self.budget, w, own, next)
    }

    /// The first site of the body of the module `m`, outside the group, that loads a module of
    /// the group whenever the body passes it ([`always_loads`]), and the modules its hops enter
    /// before that one: the parent packages Python loads first.
    fn group_entry(&self, m: u32) -> Option<(usize, Vec<u32>)> {
        let sites = self.graph.sites(m).into_iter().flatten().enumerate();
        sites
            .filter(|(_, (site, target))| always_loads(site, target))
            .find_map(|(j, _)| {
                let hops = self.reach.hops(m, j);
                let enters = hops.iter().position(|hop| self.is_member(hop.to))?;
                Some((j, hops[..enters].iter().map(|hop| hop.to).collect()))
            })
    }

    /// What an import that runs here does with the module `w` it enters, in `state`.
    fn entered(&self, w: u32, state: &mut FxHashMap<u32, State>) -> Enter {
        let member = self.is_member(w);
        match state.get(&w).copied() {
            Some(State::Loaded | State::Loading { .. }) => Enter::Pass,
            None if member => Enter::Run,
            None if !self.may_disturb(w) => {
                // Loaded before or now, it changes nothing the run reads.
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
    fn disturbs(&self, m: u32, j: usize, state: &FxHashMap<u32, State>) -> bool {
        let mut loads = Vec::new();
        (self.graph).may_load(m, j, self.reach.without, &mut loads);
        loads.into_iter().any(|load| match load {
            Load::Any => true,
            Load::Module(w) => match state.get(&w) {
                Some(State::Loaded | State::Loading { .. }) => false,
                None => self.is_member(w) || self.may_disturb(w),
            },
        })
    }

    /// The failing import, its module and site, the module the name comes from, and the hops
    /// leading to it, when `entry` is imported before any module of the group.
    fn entry(&self, entry: u32) -> Option<(u32, usize, u32, Vec<ImportHop>)> {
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
                Step::Fails(module, site, from, chain) => return Some((module, site, from, chain)),
                Step::Stops => return None,
            }
        }
        None
    }

    /// Run the body of `root`, which has not loaded yet, with the loads its sites start, until
    /// it has loaded, a `from` import fails, or what happens next is not established.
    fn load(&self, root: u32, state: &mut FxHashMap<u32, State>) -> Step {
        let graph = self.graph;
        let mut frames = vec![Frame {
            m: root,
            site: 0,
            hops: None,
            via: None,
        }];
        state.insert(root, State::Loading { at: 0 });
        while let Some(frame) = frames.last_mut() {
            let m = frame.m;
            // A module the run enters has import facts: one without may load any module.
            let facts = graph
                .facts(m)
                .expect("a module the run enters has import facts");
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
                    return Step::Fails(m, j, from, chain);
                }
                match self.entered(w, state) {
                    Enter::Pass => {}
                    Enter::Stops => return Step::Stops,
                    Enter::Run => {
                        state.insert(w, State::Loading { at: 0 });
                        frames.push(Frame {
                            m: w,
                            site: 0,
                            hops: None,
                            via: Some(hop),
                        });
                    }
                }
                continue;
            }
            if j == sites.count() {
                // The rest of the body runs before the module has loaded.
                if self.late_loads && facts.code_before.is_some() {
                    return Step::Stops;
                }
                state.insert(m, State::Loaded);
                frames.pop();
                continue;
            }
            if !self.budget.take(1) || (self.late_loads && facts.runs_code_before(j)) {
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
                frame.hops = Some((self.reach.hops(m, j), 0));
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
