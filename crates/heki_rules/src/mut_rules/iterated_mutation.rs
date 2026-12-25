//! `MUT113` (`iterated-container-mutation`, opt-in): a dict, set, or deque of a method's own
//! instance changed while the method iterates it, by code outside the loop. The next step of the
//! iteration raises `RuntimeError` ([`heki_effect::iterations`]).
//!
//! Two kinds of code run while a method iterates:
//! - code running while a generator is suspended inside the iteration (at a `yield` from which
//!   the loop goes on, or inside a `yield from`);
//! - a function the loop's body calls (a change written in the body itself is the linters'
//!   loop-iterator-mutation check).
//!
//! What runs while a generator is suspended depends on where its generator object goes. A
//! private generator runs only where the project iterates it: a loop's body runs between its
//! steps (its calls on the generator's instance count), a consuming call (`list(...)`) runs
//! nothing, and a generator suspending inside such a loop is suspended with it. Once its object
//! outlives one use of it (stored, handed to code heki does not follow, or stepped by `next()` or
//! a loop that leaves early and used again), any method of the class family can run in between,
//! apart from initialization (`MUT101`'s two-phase initialization methods run before any
//! iteration) and private methods (they run for the methods calling them, which count). A public
//! generator is an iteration the class offers its callers, as `dict.items()` is: its public
//! methods changing the container are the rest of that interface, and changing it while iterating
//! is the caller's mistake, as for a builtin container. Only the changes made by reads count
//! there: property getters and the dunder methods of the read protocols (`__getitem__`,
//! `__len__`, `__contains__`, ...). The project's own uses of a public generator count as for a
//! private one.

use super::{Checked, ClassMethods, Method, filter1_init, is_private, local_summary};
use crate::{CheckContext, ModuleUnit, SitesBySpan};
use heki_ast::Span;
use heki_diagnostics::{Diagnostic, RelatedLocation};
use heki_effect::iterations::changed_at;
use heki_effect::{
    ByFunction, CallSite, ContainerChange, ContainerIteration, FileSummary, FuncKey,
    IteratedContainer, IteratedResult, ProjectIndex, ResultIteration, SiteRole,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{LazyCell, RefCell};
use std::path::Path;
use std::rc::Rc;

/// Dunder methods of the read protocols: reading the object runs them.
const READ_DUNDERS: &[&str] = &[
    "__getitem__",
    "__missing__",
    "__len__",
    "__length_hint__",
    "__contains__",
    "__bool__",
    "__iter__",
    "__reversed__",
    "__repr__",
    "__str__",
    "__format__",
    "__hash__",
    "__eq__",
    "__ne__",
    "__lt__",
    "__le__",
    "__gt__",
    "__ge__",
    "__getattr__",
    "__getattribute__",
    "__copy__",
    "__deepcopy__",
    "__getstate__",
    "__reduce__",
    "__reduce_ex__",
];

pub(super) fn run(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.selection.is_enabled("MUT113") {
        return;
    }
    let mut sites: FxHashMap<&Path, SitesBySpan<'_>> = FxHashMap::default();
    let uses = ResultUses::default();
    // Two files may define one module, each with a method of its own under one key.
    let mut reported: FxHashSet<(&Path, FuncKey, Span, String)> = FxHashSet::default();
    let classes = ClassMethods::new(cx);
    for class in classes.checked() {
        let family = LazyCell::new(|| {
            let kin = classes.kin(cx.index, cx.decls, class);
            (classes.family(cx.decls, class), kin)
        });
        let mut visited: FxHashSet<(&Path, &FuncKey)> = FxHashSet::default();
        // A checked file has one method per definition, and its summary covers all of them.
        let checked = classes.of(class).filter_map(|g| {
            let Checked { unit, .. } = g.checked?;
            let first = visited.insert((g.path, &g.key)) && cx.enabled("MUT113", unit);
            Some((g, unit, local_summary(cx.index, g).filter(|_| first)?))
        });
        for (g, unit, local) in checked {
            let mut exposure: Option<Exposure<'_>> = None;
            let loops = &local.iteration_facts().container_iterations;
            let suspending = suspending_attrs(loops);
            let mut loop_calls: Vec<Option<LoopCalls<'_>>> = loops.iter().map(|_| None).collect();
            for (attr, container, i) in iterated_in_order(loops) {
                let it = &loops[i];
                let mut first =
                    |span| reported.insert((g.path, g.key.clone(), span, attr.to_owned()));
                if it.between.suspends && first(it.span) {
                    let exposure = exposure.get_or_insert_with(|| Exposure::of(cx, &uses, &g.key));
                    let (family, kin) = &*family;
                    let called = &kin.init_called;
                    let changing =
                        changing_methods(cx, g, attr, container, family, called, exposure);
                    report_suspended(cx, unit, g, it.span, attr, &changing, out);
                }
                if it.between.calls.is_empty() {
                    continue;
                }
                let calls = loop_calls[i].get_or_insert_with(|| {
                    let by_span = sites
                        .entry(unit.input.path.as_path())
                        .or_insert_with(|| cx.sites_by_span(unit));
                    LoopCalls::of(cx, g, it, by_span, &suspending)
                });
                for &call in calls.by_attr.get(attr).into_iter().flatten() {
                    let span = it.between.calls[call];
                    if first(span) {
                        let changes = &calls.changes[call];
                        report_called(cx, unit, g, it.span, attr, container, span, changes, out);
                    }
                }
            }
        }
    }
}

/// Each attribute a method's iterations step, with its container and the iteration (by index),
/// by attribute, container, and iteration: the order in which the first report of a call or a
/// suspension for an attribute is the one made.
fn iterated_in_order(loops: &[ContainerIteration]) -> Vec<(&str, IteratedContainer, usize)> {
    let mut out: Vec<(&str, IteratedContainer, usize)> = loops
        .iter()
        .enumerate()
        .flat_map(|(i, it)| it.iterated.iter().map(move |(a, c)| (a.as_str(), *c, i)))
        .collect();
    out.sort_by(|a, b| {
        (a.0, a.1, loops[a.2].span, &loops[a.2].between).cmp(&(
            b.0,
            b.1,
            loops[b.2].span,
            &loops[b.2].between,
        ))
    });
    out
}

/// The attributes each suspending iteration of a method steps, by the iteration's span.
fn suspending_attrs(loops: &[ContainerIteration]) -> FxHashMap<Span, FxHashSet<&str>> {
    let mut out: FxHashMap<Span, FxHashSet<&str>> = FxHashMap::default();
    for it in loops.iter().filter(|it| it.between.suspends) {
        out.entry(it.span)
            .or_default()
            .extend(it.iterated.iter().map(|(a, _)| a.as_str()));
    }
    out
}

/// What the calls in an iteration's body change, read once for all the attributes it steps.
struct LoopCalls<'a> {
    /// Per call (by its index in `BetweenSteps::calls`), the containers of the method's own
    /// instance its callees change, by callee ([`changed_at`]).
    changes: Vec<Vec<(&'a FuncKey, String, ContainerChange)>>,
    /// Per attribute, the calls a report about it may come from, in order: those changing it,
    /// and those at a suspending iteration of it, which a report of the suspension shares.
    by_attr: FxHashMap<String, Vec<usize>>,
}

impl<'a> LoopCalls<'a> {
    fn of(
        cx: &CheckContext<'a>,
        g: &Method<'_>,
        it: &ContainerIteration,
        sites: &SitesBySpan<'a>,
        suspending: &FxHashMap<Span, FxHashSet<&str>>,
    ) -> Self {
        let mut by_attr: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        let changes: Vec<_> = it
            .between
            .calls
            .iter()
            .enumerate()
            .map(|(i, span)| {
                let changes: Vec<_> = sites
                    .at(&g.key.qualname, *span)
                    .iter()
                    .flat_map(|site| changed_at(cx.index, site))
                    .collect();
                let shared = suspending.get(span).into_iter().flatten().copied();
                for attr in changes.iter().map(|(_, a, _)| a.as_str()).chain(shared) {
                    let calls = by_attr.entry(attr.to_owned()).or_default();
                    if calls.last() != Some(&i) {
                        calls.push(i);
                    }
                }
                changes
            })
            .collect();
        Self { changes, by_attr }
    }
}

/// What can run while a generator method is suspended, from where its generator objects go.
#[derive(Default)]
struct Exposure<'a> {
    /// A generator object outlives one of its caller's uses (`CallSite::result_held`): any
    /// method of the class family can run.
    held: bool,
    /// Callers outside the project can iterate it: it is public, or a public function hands it on
    /// or iterates it while suspending. The reads of the class family can run.
    offered: bool,
    /// The call sites in the bodies of the project's loops iterating it that run on the
    /// generator's own instance, with the files they are in.
    loop_calls: Vec<(&'a Path, &'a CallSite)>,
}

/// A function the object of a generator method reaches, and which of its parameters holds the
/// generator's instance (`None`: none of them is known to).
type Reached = (FuncKey, Option<u8>);

/// A step of [`Exposure::follow`]'s walk. A chain of private wrappers returning each other's
/// results is as long as the generated code makes it, so the walk keeps its own stack, in the
/// order a depth-first walk takes the steps.
enum Step<'f, 'a> {
    /// Reach `func`, whose parameter `instance` holds the generator's instance.
    Reach(&'f FuncKey, Option<u8>),
    /// Go on with the rest of the callers of `func`.
    Callers(
        &'f FuncKey,
        Option<u8>,
        std::collections::hash_set::Iter<'a, FuncKey>,
    ),
    /// Go on at the calls of `func` in one of its callers.
    Calls(Box<AtCalls<'f, 'a>>),
}

/// [`Step::Calls`]: the calls of `func`, whose parameter `instance` holds the generator's
/// instance, in `caller`, a function of the file at `path` with the uses `file` records.
struct AtCalls<'f, 'a> {
    func: &'f FuncKey,
    instance: Option<u8>,
    caller: &'a FuncKey,
    path: &'a Path,
    file: Rc<FileUses<'a>>,
    /// The index of the next call among the caller's calls of `func`, and whether the walk has
    /// followed its result into the caller's own callers already.
    next: usize,
    followed: bool,
    /// The iterations, and the objects in them, whose loop calls are added already: a loop over
    /// `zip(a(), b())` is one iteration of both results.
    added: FxHashSet<(usize, u32)>,
}

impl<'a> Exposure<'a> {
    fn of(cx: &CheckContext<'a>, uses: &ResultUses<'a>, generator: &FuncKey) -> Self {
        let mut out = Self::default();
        out.follow(cx, uses, generator);
        out
    }

    /// Add where the object `generator` returns goes at each call of it, by the uses its caller
    /// records: returned (then the same at each call of the caller, which hands it on), iterated
    /// (`IterationFacts::result_iterations`; by a generator suspending inside the iteration,
    /// too), and whether it outlives one of these uses (`CallSite::result_held`). A project
    /// function it is passed to is not followed. Each function is reached once per parameter
    /// holding the generator's instance (`Reached`).
    fn follow(&mut self, cx: &CheckContext<'a>, uses: &ResultUses<'a>, generator: &FuncKey) {
        let mut visited: FxHashSet<Reached> = FxHashSet::default();
        let mut stack = vec![Step::Reach(generator, Some(0))];
        while let Some(step) = stack.pop() {
            match step {
                Step::Reach(func, instance) => {
                    if visited.insert((func.clone(), instance)) {
                        self.offered |= !is_private(&func.qualname);
                        if let Some(callers) = cx.index.callers(func) {
                            stack.push(Step::Callers(func, instance, callers.iter()));
                        }
                    }
                }
                Step::Callers(func, instance, mut callers) => {
                    let Some(caller) = callers.next() else {
                        continue;
                    };
                    stack.push(Step::Callers(func, instance, callers));
                    if let Some((path, file)) = uses.of_file(cx.index, caller) {
                        stack.push(Step::Calls(Box::new(AtCalls {
                            func,
                            instance,
                            caller,
                            path,
                            file,
                            next: 0,
                            followed: false,
                            added: FxHashSet::default(),
                        })));
                    }
                }
                Step::Calls(at) => self.at_call(at, &mut stack),
            }
        }
    }

    /// One call of [`Step::Calls`]: a call whose result the caller hands on is followed into the
    /// caller's callers first. A loop over the call's result runs its calls on the generator's
    /// instance where they bind the object the call binds to `instance`
    /// (`ResultIteration::receivers`, `IteratedResult::arguments`).
    fn at_call<'f>(&mut self, mut at: Box<AtCalls<'f, 'a>>, stack: &mut Vec<Step<'f, 'a>>)
    where
        'a: 'f,
    {
        let file = Rc::clone(&at.file);
        let of_caller = (file.get(at.caller)).expect("`Self::of_file` found the caller");
        let calls = of_caller
            .calling
            .get(at.func)
            .map_or(&[][..], Vec::as_slice);
        let Some(&call) = calls.get(at.next) else {
            return;
        };
        if call.role == SiteRole::Call {
            if !at.followed && of_caller.handed_on.contains(&call.span) {
                let in_caller = at.instance.and_then(|p| bound_parameter(call, at.func, p));
                let caller = at.caller;
                at.followed = true;
                stack.push(Step::Calls(at));
                stack.push(Step::Reach(caller, in_caller));
                return;
            }
            self.held |= call.result_held;
            for &(n, used, result) in of_caller.iterations.get(&call.span).into_iter().flatten() {
                let objects: Vec<u32> = result
                    .arguments
                    .iter()
                    .filter(|(p, o)| Some(*p) == at.instance && at.added.insert((n, *o)))
                    .map(|(_, o)| *o)
                    .collect();
                let on_instance = |i: usize| {
                    let receiver = used.receivers.get(i).copied().flatten();
                    receiver.is_some_and(|o| objects.contains(&o))
                };
                let calls = used.between.calls.iter().enumerate();
                for (_, span) in calls.filter(|(i, _)| on_instance(*i)) {
                    let found = of_caller.at.get(span).into_iter().flatten();
                    self.loop_calls.extend(found.map(|site| (at.path, *site)));
                }
            }
        }
        at.next += 1;
        at.followed = false;
        stack.push(Step::Calls(at));
    }
}

/// What a function does with the objects its project calls return: what [`Exposure::follow`]
/// and [`generators_reached`] read of it, by call.
#[derive(Default)]
struct CallerUses<'i> {
    /// Its call sites of each project callee.
    calling: FxHashMap<&'i FuncKey, Vec<&'i CallSite>>,
    /// Its call sites by span.
    at: FxHashMap<Span, Vec<&'i CallSite>>,
    /// Its iterations of each call's result, by the call's span, with their positions among its
    /// `result_iterations`.
    iterations: FxHashMap<Span, Vec<(usize, &'i ResultIteration, &'i IteratedResult)>>,
    /// The spans of the calls whose result it hands on: it returns the object, or iterates it
    /// while suspending (a generator delegating to it). Its own callers then run while a
    /// generator that object holds is suspended.
    handed_on: FxHashSet<Span>,
}

/// The [`CallerUses`] of the functions of a file.
type FileUses<'i> = ByFunction<'i, CallerUses<'i>>;

/// The [`CallerUses`] of the project's functions, made for a whole file the first time one of its
/// functions is asked for, so that each call site and iteration is read once.
#[derive(Default)]
pub(super) struct ResultUses<'i> {
    files: RefCell<FxHashMap<&'i Path, Rc<FileUses<'i>>>>,
}

impl<'i> ResultUses<'i> {
    /// The uses of the functions of `func`'s file, which has an entry for `func`, and its path.
    fn of_file(
        &self,
        index: &'i ProjectIndex,
        func: &FuncKey,
    ) -> Option<(&'i Path, Rc<FileUses<'i>>)> {
        let path = index.file_of(func)?;
        let mut files = self.files.borrow_mut();
        let uses = (files.entry(path)).or_insert_with(|| Rc::new(index.facts_in(path, file_uses)));
        uses.get(func).map(|_| (path, Rc::clone(uses)))
    }
}

fn file_uses(file: &FileSummary) -> FxHashMap<&FuncKey, CallerUses<'_>> {
    let mut out: FxHashMap<&FuncKey, CallerUses<'_>> = FxHashMap::default();
    for site in &file.call_sites {
        let of_caller = out.entry(&site.caller).or_default();
        of_caller.at.entry(site.span).or_default().push(site);
        for bc in site.project_callees() {
            of_caller.calling.entry(&bc.callee).or_default().push(site);
        }
        if site.role == SiteRole::Return {
            of_caller.handed_on.insert(site.span);
        }
    }
    for (key, summary) in &file.local_functions {
        let iterations = summary.iteration_facts().result_iterations.iter();
        for (n, used) in iterations.enumerate() {
            let of_caller = out.entry(key).or_default();
            for result in &used.results {
                let at = of_caller.iterations.entry(result.call).or_default();
                at.push((n, used, result));
                if used.between.suspends {
                    of_caller.handed_on.insert(result.call);
                }
            }
        }
    }
    out
}

/// The generator methods suspending inside an iteration of their own containers whose objects
/// the calls of the `changed` functions, or of the `callees`, may hand their callers: those
/// callees themselves, and in turn the callees of the calls whose results they hand on (the
/// relation [`Exposure::follow`] walks up).
pub(super) fn generators_reached<'a>(
    index: &'a ProjectIndex,
    changed: &'a [FuncKey],
    callees: &[&'a FuncKey],
) -> Vec<&'a FuncKey> {
    let uses = ResultUses::default();
    let callees_of = |f: &FuncKey| -> Vec<&'a FuncKey> {
        uses.of_file(index, f)
            .map(|(_, uses)| {
                uses.get(f)
                    .into_iter()
                    .flat_map(|of| of.calling.keys().copied())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut stack: Vec<&FuncKey> = changed.iter().flat_map(&callees_of).collect();
    stack.extend(callees.iter().copied());
    let mut seen: FxHashSet<&FuncKey> = FxHashSet::default();
    let mut out = Vec::new();
    while let Some(f) = stack.pop() {
        if !seen.insert(f) {
            continue;
        }
        if suspends(index, f) {
            out.push(f);
        }
        let Some((_, file_uses)) = uses.of_file(index, f) else {
            continue;
        };
        let of_f = file_uses.get(f).expect("it has an entry");
        for span in &of_f.handed_on {
            let calls = of_f.at.get(span).into_iter().flatten();
            for call in calls.filter(|s| s.role == SiteRole::Call) {
                stack.extend(call.project_callees().iter().map(|bc| &bc.callee));
            }
        }
    }
    out
}

/// Whether `func` is a generator suspending inside an iteration of its own containers.
pub(super) fn suspends(index: &ProjectIndex, func: &FuncKey) -> bool {
    index.summary(func).is_some_and(|s| {
        s.iteration_facts()
            .container_iterations
            .iter()
            .any(|it| it.between.suspends)
    })
}

/// The parameter of the calling function that `call` binds, as itself, to parameter `p` of
/// `func`.
fn bound_parameter(call: &CallSite, func: &FuncKey, p: u8) -> Option<u8> {
    let bound = call
        .project_callees()
        .iter()
        .find(|bc| bc.callee == *func)?;
    match bound.params.get(usize::from(p))?.param {
        Some((i, None)) => Some(i),
        _ => None,
    }
}

/// A method changing the container a suspended generator iterates, and where it does.
struct Changing<'a> {
    key: &'a FuncKey,
    place: Option<(&'a Path, Span, String)>,
}

/// The methods of `family` that change the container `self.<attr>` holds (`container`) and can
/// run while the generator `g` is suspended iterating it (`exposure`): the class's own methods
/// first.
fn changing_methods<'m, 'a: 'm>(
    cx: &CheckContext<'a>,
    g: &Method<'a>,
    attr: &str,
    container: IteratedContainer,
    family: &[&'m Method<'a>],
    init_called: &FxHashSet<FuncKey>,
    exposure: &Exposure<'a>,
) -> Vec<Changing<'m>> {
    let breaks = |key: &FuncKey| {
        cx.index
            .summary(key)
            .and_then(|s| s.iteration_facts().changes_self_containers.get(attr))
            .is_some_and(|c| container.broken_by(*c))
    };
    let mut out: Vec<Changing<'m>> = Vec::new();
    let mut seen: FxHashSet<&FuncKey> = FxHashSet::default();
    for m in family {
        let counts = exposure.held && !is_private(m.name())
            || (exposure.held || exposure.offered) && reads(cx, m);
        if m.key == g.key || !counts || filter1_init(m, init_called) || !breaks(&m.key) {
            continue;
        }
        if seen.insert(&m.key) {
            let place = change_site(cx, m, attr, container).map(|span| {
                (
                    m.path,
                    span,
                    format!("`{}` changes `self.{attr}`", m.key.qualname),
                )
            });
            out.push(Changing { key: &m.key, place });
        }
    }
    let members: FxHashMap<&FuncKey, &'m Method<'a>> =
        family.iter().map(|m| (&m.key, *m)).collect();
    for &(path, site) in &exposure.loop_calls {
        for m in site
            .project_callees()
            .iter()
            .filter_map(|bc| members.get(&bc.callee))
        {
            if m.key != g.key && breaks(&m.key) && seen.insert(&m.key) {
                let message = format!(
                    "`{}` calls `{}` while iterating `{}`",
                    site.caller.qualname, m.key.qualname, g.key.qualname
                );
                out.push(Changing {
                    key: &m.key,
                    place: Some((path, site.span, message)),
                });
            }
        }
    }
    let owner = class_of(&g.key);
    out.sort_by_key(|c| {
        let own = c.key.module == g.key.module && class_of(c.key) == owner;
        (!own, c.key.clone())
    });
    out
}

/// A property getter, or a dunder method reading the object: code its callers do not see as a
/// change.
fn reads(cx: &CheckContext<'_>, m: &Method<'_>) -> bool {
    READ_DUNDERS.contains(&m.name())
        || cx
            .decls
            .function_decl(&m.key)
            .is_some_and(|d| d.is_property)
}

/// Where `m` changes the container `self.<attr>` holds (`container`): its own first change, or
/// else its first call that changes it.
fn change_site(
    cx: &CheckContext<'_>,
    m: &Method<'_>,
    attr: &str,
    container: IteratedContainer,
) -> Option<Span> {
    if let Some(span) = local_summary(cx.index, m)
        .and_then(|s| s.iteration_facts().self_container_change_sites.get(attr))
        .and_then(|spans| spans.first())
    {
        return Some(*span);
    }
    (cx.index.calls_in(m.path, &m.key))
        .filter(|s| {
            changed_at(cx.index, s)
                .iter()
                .any(|(_, a, change)| a == attr && container.broken_by(*change))
        })
        .map(|s| s.span)
        .min()
}

/// The owner class of a method, module-relative.
fn class_of(key: &FuncKey) -> &str {
    key.qualname
        .rsplit_once('.')
        .map_or(key.qualname.as_str(), |(owner, _)| owner)
}

fn report_suspended(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    g: &Method<'_>,
    iteration: Span,
    attr: &str,
    changing: &[Changing<'_>],
    out: &mut Vec<Diagnostic>,
) {
    let Some(named) = changing.first() else {
        return;
    };
    let related: Vec<RelatedLocation> = changing
        .iter()
        .filter_map(|c| {
            let (path, span, message) = c.place.as_ref()?;
            Some(cx.related_at(path, *span, message.clone()))
        })
        .collect();
    if let Some(d) = cx.emit(
        out,
        "MUT113",
        unit,
        iteration,
        &g.key.qualname,
        format!("{}.{attr}", class_of(&g.key)),
        format!(
            "`{}` suspends at a `yield` while iterating `self.{attr}`, which `{}` changes in place, so resuming it after that change raises `RuntimeError`",
            g.key.qualname, named.key.qualname
        ),
        Some(
            "iterate over a snapshot taken before the loop (`list(...)` of what it iterates), or change the container only when no generator iterates it"
                .to_owned(),
        ),
        &[],
    ) {
        d.related = related;
    }
}

/// `changes`: what the callees of the call at `span` change ([`LoopCalls::changes`]).
#[allow(clippy::too_many_arguments)]
fn report_called(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    g: &Method<'_>,
    iteration: Span,
    attr: &str,
    container: IteratedContainer,
    span: Span,
    changes: &[(&FuncKey, String, ContainerChange)],
    out: &mut Vec<Diagnostic>,
) {
    let mut changing: Vec<&FuncKey> = changes
        .iter()
        .filter(|(_, a, change)| a == attr && container.broken_by(*change))
        .map(|(callee, _, _)| *callee)
        .collect();
    changing.sort();
    changing.dedup();
    let Some(callee) = changing.first() else {
        return;
    };
    let related = cx.related_at(
        &unit.input.path,
        iteration,
        format!("`{}` iterates `self.{attr}` here", g.key.qualname),
    );
    if let Some(d) = cx.emit(
        out,
        "MUT113",
        unit,
        span,
        &g.key.qualname,
        format!("{}.{attr}", class_of(&g.key)),
        format!(
            "`{}` calls `{}`, which changes `self.{attr}` in place while `{}` iterates it, so the loop's next step raises `RuntimeError`",
            g.key.qualname, callee.qualname, g.key.qualname
        ),
        Some(
            "iterate over a snapshot taken before the loop (`list(...)` of what it iterates), or collect the changes and apply them after the loop"
                .to_owned(),
        ),
        &[],
    ) {
        d.related = vec![related];
    }
}
